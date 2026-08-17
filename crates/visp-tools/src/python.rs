use async_trait::async_trait;
use monty_pool::{
    Checkout, OnPrint, Pool, PoolConfig, PoolError, ReplConfig, ResumeValue, TurnEvent,
    on_print_sync,
};
use monty_types::MontyObject;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use visp_core::tool::{Tool, ToolContext, ToolResult};

use crate::truncate::{DEFAULT_MAX_OUTPUT_BYTES, truncate_output};

const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// monty worker 并发上限：限制子进程数量，防止 FD 耗尽
/// （monty-pool 默认 max=CPU 核数，worker 常驻不回收会吃光文件描述符）
const MAX_WORKERS: usize = 4;
/// 池空闲超过此时长即关闭并回收 worker（释放 FD）
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// 空闲检查周期
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// 懒加载池的共享状态：支持空闲回收后重建
struct PoolState {
    pool: Option<Arc<Pool>>,
    last_used: Option<Instant>,
}

/// 在安全沙箱中执行 Python 代码的工具（monty 解释器 worker 池）
///
/// monty 是纯 Rust 的 Python 子集解释器：支持 json/math/re/datetime/collections/
/// dataclasses/asyncio 等标准库子集，不支持第三方库、类继承/元类；
/// 文件系统/网络/宿主函数调用全部阻断。
pub struct RunPythonTool {
    monty_bin: PathBuf,
    state: Arc<AsyncMutex<PoolState>>,
    default_timeout_secs: u64,
    max_output_bytes: usize,
}

impl RunPythonTool {
    pub fn new(monty_bin: PathBuf) -> Self {
        let state = Arc::new(AsyncMutex::new(PoolState {
            pool: None,
            last_used: None,
        }));
        spawn_idle_reaper(state.clone());
        Self {
            monty_bin,
            state,
            default_timeout_secs: DEFAULT_TIMEOUT_SECS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    /// 从 daemon 配置的 raw toml 值构造
    pub fn from_toml(raw: Option<&toml::Value>, monty_bin: PathBuf) -> Self {
        let mut timeout = DEFAULT_TIMEOUT_SECS;
        let mut max_output = DEFAULT_MAX_OUTPUT_BYTES;

        if let Some(config) = raw.and_then(|v| v.as_table()) {
            if let Some(t) = config
                .get("default_timeout_secs")
                .and_then(|v| v.as_integer())
                && t > 0
            {
                timeout = t as u64;
            }
            if let Some(o) = config.get("max_output_bytes").and_then(|v| v.as_integer())
                && o > 0
            {
                max_output = o as usize;
            }
        }

        let state = Arc::new(AsyncMutex::new(PoolState {
            pool: None,
            last_used: None,
        }));
        spawn_idle_reaper(state.clone());
        Self {
            monty_bin,
            state,
            default_timeout_secs: timeout,
            max_output_bytes: max_output,
        }
    }

    /// 懒加载 worker 池；request_timeout 作为池级硬超时（首次创建时固化）。
    /// 池空闲超时后会被回收，下次执行时重建。
    async fn pool(&self, timeout_secs: u64) -> Result<Arc<Pool>, String> {
        let mut st = self.state.lock().await;
        st.last_used = Some(Instant::now());
        if let Some(p) = &st.pool {
            return Ok(p.clone());
        }
        let mut cfg = PoolConfig::subprocess(&self.monty_bin);
        cfg.request_timeout = Some(Duration::from_secs(timeout_secs));
        cfg.max_processes = MAX_WORKERS;
        let pool = Pool::new(cfg)
            .await
            .map(Arc::new)
            .map_err(|e| format!("Failed to start monty pool: {}", e))?;
        st.pool = Some(pool.clone());
        Ok(pool)
    }

    /// 驱动一次 feed：循环处理挂起事件直到 Complete
    async fn run_feed(
        &self,
        session: &mut Checkout,
        code: &str,
        inputs: Vec<(String, MontyObject)>,
        on_print: OnPrint<'_>,
    ) -> Result<(), String> {
        let mut event = session
            .feed(code, inputs, vec![], false, on_print)
            .await
            .map_err(|e| self.map_pool_error(e))?;
        loop {
            match event {
                TurnEvent::Complete(_) => return Ok(()),
                TurnEvent::FunctionCall { .. } => {
                    // 宿主函数未注册 → NameError
                    event = session
                        .resume(ResumeValue::NotFound, on_print)
                        .await
                        .map_err(|e| self.map_pool_error(e))?;
                }
                TurnEvent::OsCall { .. } => {
                    // 文件系统/网络调用 → 拒绝（沙箱内抛 PermissionError/RuntimeError）
                    event = session
                        .resume(ResumeValue::NotHandled, on_print)
                        .await
                        .map_err(|e| self.map_pool_error(e))?;
                }
                TurnEvent::NameLookup { .. } => {
                    // 未定义名称 → NameError
                    event = session
                        .resume_name_lookup(None, on_print)
                        .await
                        .map_err(|e| self.map_pool_error(e))?;
                }
                TurnEvent::ResolveFutures { .. } => {
                    // 无外部 future 可解析
                    event = session
                        .resume_futures(vec![], on_print)
                        .await
                        .map_err(|e| self.map_pool_error(e))?;
                }
            }
        }
    }

    /// 将 PoolError 映射为面向用户的错误信息
    fn map_pool_error(&self, e: PoolError) -> String {
        match &e {
            PoolError::Runtime(exc) => format!("Python exception: {}", exc),
            PoolError::Timeout { timeout } => format!(
                "Python execution timed out after {} seconds",
                timeout.as_secs()
            ),
            PoolError::Crashed { .. } => format!("monty worker crashed: {}", e),
            _ => format!("monty execution failed: {}", e),
        }
    }
}

/// 后台回收空闲池：池长时间未使用且有空闲 worker 时 close 并置 None，
/// 下次 execute 重建。防止 monty worker 子进程常驻耗尽文件描述符。
fn spawn_idle_reaper(state: Arc<AsyncMutex<PoolState>>) {
    // 无 tokio runtime（如纯单元测试）时跳过；池也不会真正创建。
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    handle.spawn(async move {
        loop {
            tokio::time::sleep(IDLE_CHECK_INTERVAL).await;
            let should_close = {
                let st = state.lock().await;
                match (&st.pool, st.last_used) {
                    // 仅当池有空闲 worker 且长时间未使用才关闭；
                    // 有活跃 checkout 时 idle_workers() 为 0，不关闭。
                    (Some(p), Some(last)) => last.elapsed() > IDLE_TIMEOUT && p.idle_workers() > 0,
                    _ => false,
                }
            };
            if should_close {
                let pool = state.lock().await.pool.take();
                if let Some(p) = pool {
                    tracing::info!("run_python: closing idle monty pool to release resources");
                    p.close().await;
                }
            }
        }
    });
}

#[async_trait]
impl Tool for RunPythonTool {
    fn name(&self) -> &str {
        "run_python"
    }

    fn category(&self) -> &str {
        "common"
    }

    fn description(&self) -> &str {
        "Execute Python code in a secure sandbox (monty interpreter, a safe Python subset). \
         Supports standard-library subsets like json, math, re, datetime, collections, dataclasses, asyncio. \
         No third-party packages, no class inheritance/metaclasses. \
         Filesystem, network, and host function calls are all blocked. \
         Optional `files` map is injected into the sandbox as the `files` dict (path -> content) \
         for pure-computation build logic that needs module contents without filesystem access. \
         Timeout is configurable (default 30s)."
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Python code to execute in the sandbox."
                },
                "files": {
                    "type": "object",
                    "description": "Optional map of file path -> content, injected into the sandbox as the `files` dict (path -> content). Use for build logic that needs module contents without filesystem access."
                },
                "timeout": {
                    "type": "integer",
                    "description": "Optional timeout in seconds (default: 30)."
                }
            },
            "required": ["code"]
        })
    }

    fn requires_approval_for(&self, _arguments: &serde_json::Value) -> bool {
        // 沙箱安全，默认不审批
        false
    }

    async fn execute(&self, arguments: serde_json::Value, _context: &ToolContext) -> ToolResult {
        let code = match arguments.get("code").and_then(|v| v.as_str()) {
            Some(c) if !c.trim().is_empty() => c,
            Some(_) => return ToolResult::error("Code is empty"),
            None => return ToolResult::error("Missing required parameter: code"),
        };

        let timeout_secs = arguments
            .get("timeout")
            .and_then(|v| v.as_u64())
            .unwrap_or(self.default_timeout_secs);

        // 可选 files 参数：{path: content} 注入沙箱为 `files` 字典（内存数据，
        // 不涉及文件系统访问，保持沙箱隔离）
        let mut inputs: Vec<(String, MontyObject)> = Vec::new();
        if let Some(files) = arguments.get("files").and_then(|v| v.as_object()) {
            let dict: Vec<(MontyObject, MontyObject)> = files
                .iter()
                .map(|(k, v)| {
                    (
                        MontyObject::String(k.clone()),
                        MontyObject::String(v.as_str().unwrap_or("").to_string()),
                    )
                })
                .collect();
            inputs.push(("files".to_owned(), MontyObject::Dict(dict.into())));
        }

        let pool = match self.pool(timeout_secs).await {
            Ok(p) => p,
            Err(e) => return ToolResult::error(e),
        };

        let mut session = match pool.checkout(&ReplConfig::default()).await {
            Ok(s) => s,
            Err(e) => return ToolResult::error(format!("Failed to checkout monty session: {}", e)),
        };

        // on_print 闭包通过 Arc<Mutex> 收集 stdout（闭包需 Send + 'static 捕获）
        let output = Arc::new(std::sync::Mutex::new(String::new()));
        let mut on_print = on_print_sync({
            let output = Arc::clone(&output);
            move |_stream, text| {
                output.lock().unwrap().push_str(text);
            }
        });

        let result = self
            .run_feed(&mut session, code, inputs, &mut on_print)
            .await;
        // 出错时也尝试归还 worker（Runtime 异常后 session 仍可用；
        // Timeout/Crashed 时 worker 已被杀，finish 失败则 drop 兜底）
        let _ = session.finish().await;

        match result {
            Ok(()) => {
                let out = output.lock().unwrap().clone();
                let truncated = truncate_output(&out, self.max_output_bytes);
                tracing::info!(output_len = truncated.len(), "run_python: completed");
                ToolResult::success(truncated)
            }
            Err(e) => {
                tracing::warn!(error = %e, "run_python: execution failed");
                ToolResult::error(e)
            }
        }
    }
}

#[cfg(test)]
#[path = "python_tests.rs"]
mod tests;
