use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock as StdRwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use tokio::sync::{Notify, RwLock, mpsc};
use tonic::{Request, Response, Status, Streaming};

use visp_codegraph::CodeGraph;
use visp_core::{
    agent::{AgentConfig, AgentEvent, PermissionKind, UserQueryResult},
    approval::ApprovalRecord,
    bus::BusEvent,
    context::ContextTrimmer,
    message::{Message, MessageType, Role, estimate_message_tokens},
    provider::{LlmConfig, LlmProvider},
    rules::RuleEngine,
    session::{SessionManager, SessionStatus},
    tool::ToolContext,
    tool_registry::ToolRegistry,
};
use visp_daemon::bus::{BusEnvelope, EventBus};
use visp_daemon::prompt_snapshot::SnapshotTracker;
use visp_daemon::pruning_assembly::ContextTrimmerAssembly;
use visp_daemon::reload::{ReloadCore, ReloadDomain, ReloadItem};
use visp_hooks::{
    HookContext, HookEvent, HookEventName, HookPayload, Origin, PermissionOutcome,
    PermissionResultPayload, SessionEndPayload, SessionSource, VISP_HOOK_SCHEMA,
};
use visp_mcp::manager::McpManager;
use visp_proto::visp::{self as proto, coder_daemon_server::CoderDaemon};

use crate::config::DaemonConfig;
use crate::config::LlmModelConfig;
use crate::shutdown::{HOOK_DRAIN_BUDGET, HookDrainHost};
use visp_daemon::hook_runtime::HookStatsSource;
use visp_db::SqliteSessionStore;

use tokio_util::sync::CancellationToken;
use visp_core::compaction::CheckpointStore;
use visp_daemon::compactor::{
    CompactionEcho, CompactionGuard, CompactionJob, EchoTranscript, SUMMARY_LANGUAGE,
    SUMMARY_SYSTEM_ECHO_TITLE, compaction_guard, policy_from_section, run_compaction_with_echo,
};

type ResponseStream =
    Pin<Box<dyn futures::Stream<Item = Result<proto::ServerMessage, tonic::Status>> + Send>>;
type CodeGraphMap = Arc<RwLock<HashMap<String, Arc<CodeGraph>>>>;

/// `Lagged` 回放的节流窗口：同一连接在窗口内最多回放一次，避免风暴下重复回放。
const LAGGED_REPLAY_THROTTLE: Duration = Duration::from_millis(500);

/// 连接级回放状态（inbound 与 outbound 共享）。
///
/// - `target`：inbound 收到 `JoinSession` 时登记的「当前正在查看的 session」；
/// - `replayed_upto`：各 session 已回放到的 history 长度，用于增量回放去重
///   （避免把已收帧再发一遍）；
/// - `last_replay`：上次回放时刻，配合 `window` 做节流。
struct ReplayState {
    target: Option<String>,
    replayed_upto: HashMap<String, usize>,
    last_replay: Option<Instant>,
    window: Duration,
}

impl ReplayState {
    fn new(window: Duration) -> Self {
        Self {
            target: None,
            replayed_upto: HashMap::new(),
            last_replay: None,
            window,
        }
    }

    /// 登记目标 session 及其已回放水位（inbound `JoinSession` 回放完成后调用）。
    fn set_target(&mut self, session_id: &str, replayed_upto: usize) {
        self.target = Some(session_id.to_owned());
        self.replayed_upto
            .insert(session_id.to_owned(), replayed_upto);
    }

    /// 该 session 下一次增量回放的起始下标。
    fn replay_from(&self, session_id: &str) -> usize {
        self.replayed_upto.get(session_id).copied().unwrap_or(0)
    }

    /// 节流：距上次回放是否已过窗口（首次恒允许）。
    fn throttle_allows(&self, now: Instant) -> bool {
        match self.last_replay {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= self.window,
        }
    }

    /// 记录一次回放：推进水位并刷新节流时刻。
    fn note_replayed(&mut self, session_id: &str, replayed_upto: usize, now: Instant) {
        self.replayed_upto
            .insert(session_id.to_owned(), replayed_upto);
        self.last_replay = Some(now);
    }
}

/// daemon 侧待响应的用户查询：回传通道 + 关联 session（`PermissionResult` 载荷需要）。
///
/// 该表挂在 daemon 全局（而非单条 Chat 连接）：断线后仍保留回传通道，
/// 重连的 `JoinSession` 才能把 pending 提问/审批重发成可交互帧（P1-17）。
struct PendingQuery {
    /// 把 `UserResponse` 直接回传给等待中的 agent loop。
    respond: mpsc::Sender<UserQueryResult>,
    /// 该查询所属 session（取自 `UserQuery` 帧）。
    session_id: String,
    /// 原始提问载荷：重发实时帧时原样复用。
    message: String,
    options: Vec<String>,
    allow_other: bool,
    kind: PermissionKind,
}

/// 构造某 session 当前 pending 的实时 `UserQuery` 帧（按 query_id 排序，确定性）。
///
/// `JoinSession` 回放完成后调用：把断线期间产生的 pending 提问/审批重新变成
/// 可交互弹窗（P1-17）。复用实时帧格式与 query_id，应答仍走原回传通道。
fn pending_user_query_frames(
    pending: &Mutex<HashMap<String, PendingQuery>>,
    session_id: &str,
) -> Vec<proto::ServerMessage> {
    let guard = pending.lock().unwrap();
    let mut entries: Vec<(&String, &PendingQuery)> = guard
        .iter()
        .filter(|(_, q)| q.session_id == session_id)
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
        .into_iter()
        .map(|(query_id, q)| proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UserQuery(
                proto::UserQuery {
                    query_id: query_id.clone(),
                    message: q.message.clone(),
                    options: q.options.clone(),
                    allow_other: q.allow_other,
                    session_id: q.session_id.clone(),
                    kind: proto_user_query_kind(q.kind),
                },
            )),
        })
        .collect()
}

/// 某 session 当前 pending 提问的 message 文本集合。
///
/// 用于回放去重：pending 问题随后会以实时 `UserQuery` 重发，历史里对应的
/// 只读 `UserQueryNotice` 不再重复展示。
fn pending_query_messages(
    pending: &Mutex<HashMap<String, PendingQuery>>,
    session_id: &str,
) -> HashSet<String> {
    pending
        .lock()
        .unwrap()
        .values()
        .filter(|q| q.session_id == session_id && q.kind == PermissionKind::Question)
        .map(|q| q.message.clone())
        .collect()
}

pub struct CoderDaemonService {
    #[allow(dead_code)]
    provider: Arc<StdRwLock<Arc<dyn LlmProvider>>>,
    /// 全部模型 provider（key 为 `{provider}/{model}` 及其别名），
    /// 供手动 `/compact` 按会话 model 精确取 provider。
    providers: HashMap<String, Arc<dyn LlmProvider>>,
    tool_registry: Arc<ToolRegistry>,
    rule_engine: Arc<RuleEngine>,
    /// 共享 reload 核心（显式 `/reload` 入口；自动监听路径复用同一实例）。
    reload_core: Arc<ReloadCore>,
    /// 已捕获过 prompt 快照的 `(cwd, LlmConfig)` 集合；reload 后据此重捕，
    /// `ConfigUpdate` 捕获成功时登记（与 main.rs 启动捕获共用同一实例）。
    snapshot_tracker: Arc<SnapshotTracker>,
    session_mgr: Arc<SessionManager>,
    #[allow(dead_code)]
    agent_config: AgentConfig,
    start_time: Instant,
    /// Phase 5: lazy-loaded CodeGraph instances per project path
    codegraphs: CodeGraphMap,
    /// 默认 LLM 配置（来自 daemon.toml），create_session 时与客户端配置合并
    default_llm_config: LlmConfig,
    /// 完整 daemon 配置（visp_config 运行时函数使用）
    daemon_config: Arc<DaemonConfig>,
    /// 上下文裁剪器（会话维度工厂）
    context_trimmer: Arc<dyn ContextTrimmer + Send + Sync>,
    /// MCP 服务器管理器
    mcp_manager: Arc<McpManager>,
    /// 模型显示标签列表（格式 "{name}({provider})"，用于 proto Session.available_models）
    available_models: Vec<String>,
    /// 完整模型配置列表
    model_configs: Vec<LlmModelConfig>,
    /// 模型 key 列表（格式 "{provider}/{name}"，用于 proto Session.model_keys）
    model_config_keys: Vec<String>,
    // ── 多 Agent Orchestrator 通道 ──
    /// 向 Orchestrator 发送取消信号
    cancel_tx: mpsc::Sender<visp_agent::orchestrator::CancelSignal>,
    /// 显示面事件总线：每个 Chat 连接 `subscribe()` 独立订阅（设计 §5 D3）。
    bus: Arc<EventBus>,
    /// 向 Orchestrator 发送 ClientMessage（CLI 输入）
    client_tx: mpsc::Sender<visp_agent::orchestrator::ClientMessage>,
    /// daemon 全局待响应查询（query_id → 回传通道与载荷），跨 Chat 连接共享。
    pending_queries: Arc<Mutex<HashMap<String, PendingQuery>>>,
    /// 全局 pending 登记任务是否已启动（每 service 实例一次）。
    pending_registrar_started: Arc<AtomicBool>,
    // ── 优雅关停管道（设计 D13）──
    /// Shutdown RPC 完成后唤醒 daemon main 执行进程级清理。
    shutdown_notify: Arc<Notify>,
    /// 关停期的 hook 有界 drain 宿主（1a 为空实现，1b-2c 接真实执行器）。
    hook_drain: Arc<dyn HookDrainHost>,
    /// 只读 hook 计数/规则摘要来源（`GetHookStats` RPC；无运行时为全零实现）。
    hook_stats: Arc<dyn HookStatsSource>,
    /// 终止态抑制标记：首次关停后置位，`SessionEnd` 只发一次。
    /// 以 `Arc` 共享给 Chat 的 inbound 任务，使 `PermissionResult` 发射点也能感知终止态。
    shutting_down: Arc<AtomicBool>,
}

// gRPC 辅助方法返回 Result<_, tonic::Status>（约 176 字节），
// 触发 clippy::result_large_err（CI 以 -D warnings 运行）。
// 与下方 CoderDaemon trait impl 块同一根因。
#[allow(clippy::result_large_err)]
impl CoderDaemonService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        model_configs: Vec<LlmModelConfig>,
        tool_registry: Arc<ToolRegistry>,
        rule_engine: Arc<RuleEngine>,
        reload_core: Arc<ReloadCore>,
        snapshot_tracker: Arc<SnapshotTracker>,
        session_mgr: Arc<SessionManager>,
        #[allow(dead_code)] agent_config: AgentConfig,
        daemon_config: Arc<DaemonConfig>,
        context_trimmer: Arc<dyn ContextTrimmer + Send + Sync>,
        mcp_manager: Arc<McpManager>,
        available_models: Vec<String>,
        cancel_tx: mpsc::Sender<visp_agent::orchestrator::CancelSignal>,
        bus: Arc<EventBus>,
        client_tx: mpsc::Sender<visp_agent::orchestrator::ClientMessage>,
        shutdown_notify: Arc<Notify>,
        hook_drain: Arc<dyn HookDrainHost>,
        hook_stats: Arc<dyn HookStatsSource>,
        providers: HashMap<String, Arc<dyn LlmProvider>>,
    ) -> Result<Self, String> {
        // 查找默认模型（匹配 {provider}/{name} 或 {provider}/{model} 格式）
        let default_idx = if let Some(ref default_key) = daemon_config.llm.default {
            match model_configs
                .iter()
                .position(|mc| mc.matches_key(default_key))
            {
                Some(idx) => {
                    tracing::info!(
                        default = %default_key,
                        "using llm.default model for new sessions"
                    );
                    idx
                }
                None => {
                    tracing::warn!(
                        default = %default_key,
                        available = %model_configs.iter().map(|m| m.key()).collect::<Vec<_>>().join(", "),
                        "llm.default points to unknown model, falling back to first model"
                    );
                    0
                }
            }
        } else {
            tracing::info!("llm.default not set, using first model as default");
            0
        };
        let default_cfg = &model_configs[default_idx];

        let initial_provider =
            visp_llm::factory::create_llm_provider(default_cfg).map_err(|error| {
                format!(
                    "failed to create initial LLM provider '{}': {error}",
                    default_cfg.key()
                )
            })?;

        // 使用 visp_config 构建默认 LLM 配置（含 per-model thinking_budget_tokens 与 langfuse）
        let mut default_llm_config = visp_config::build_llm_config_from_model(
            default_cfg,
            Some(&daemon_config.observability),
        );
        // 合并 [llm.extra] 自定义参数与全局 thinking_budget_tokens
        // （per-model 值已在 build_llm_config_from_model 中注入，优先级最高）
        for (k, v) in &daemon_config.llm.extra {
            default_llm_config
                .extra
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        if let Some(budget) = daemon_config.llm.thinking_budget_tokens {
            default_llm_config
                .extra
                .entry("thinking_budget_tokens".into())
                .or_insert_with(|| budget.to_string());
        }
        // per-model use_tool / image_generation 覆盖
        default_llm_config.use_tool = default_cfg.use_tool.unwrap_or(true);
        default_llm_config.image_generation = default_cfg.image_generation.unwrap_or(false);
        let model_config_keys: Vec<String> = model_configs.iter().map(|mc| mc.key()).collect();
        Ok(Self {
            provider: Arc::new(StdRwLock::new(initial_provider)),
            providers,
            tool_registry,
            rule_engine,
            reload_core,
            snapshot_tracker,
            session_mgr,
            agent_config,
            start_time: Instant::now(),
            codegraphs: Arc::new(RwLock::new(HashMap::new())),
            default_llm_config,
            daemon_config,
            context_trimmer,
            mcp_manager,
            available_models,
            model_configs,
            model_config_keys,
            cancel_tx,
            bus,
            client_tx,
            pending_queries: Arc::new(Mutex::new(HashMap::new())),
            pending_registrar_started: Arc::new(AtomicBool::new(false)),
            shutdown_notify,
            hook_drain,
            hook_stats,
            shutting_down: Arc::new(AtomicBool::new(false)),
        })
    }

    /// 标记关停开始；`true` 表示本次是首次（一次性终态动作的前置判定）。
    fn begin_shutdown(&self) -> bool {
        self.shutting_down
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// 关停是否已开始（终止态：此后不再派发 hook 事件）。
    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    /// 启动 daemon 级 pending 查询登记任务（每 service 实例一次）。
    ///
    /// 不能只依赖某个 Chat 连接的 outbound：断线期间产生的 `UserQuery` 没有
    /// 连接订阅总线，若不在此登记，重连 JoinSession 就检测不到 pending 提问。
    fn ensure_pending_registrar(&self) {
        if self.pending_registrar_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut rx = self.bus.subscribe();
        let pending = self.pending_queries.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(envelope) => {
                        let BusEvent::Frame(frame) = envelope.event else {
                            continue;
                        };
                        if let AgentEvent::UserQuery {
                            query_id,
                            message,
                            options,
                            allow_other,
                            kind,
                            respond,
                        } = frame.event
                        {
                            pending.lock().unwrap().insert(
                                query_id,
                                PendingQuery {
                                    respond,
                                    session_id: frame.session_id,
                                    message,
                                    options,
                                    allow_other,
                                    kind,
                                },
                            );
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    /// 直投 daemon 级关停 `SessionEnd`（设计 D13 / §6.4）。
    ///
    /// `ShutdownRequest` 不携带 session id，故以空 `session_id` 表达 daemon 级终态；
    /// per-session 细化留待后续（活跃会话追踪，历史会话会误发，见已知限制）。
    ///
    /// **不经总线**：经 [`HookDrainHost::emit_terminal`] 同步直投 hook 执行器。若走总线，
    /// 关停随后立即置 `accepting=false`（drain），总线消费者可能尚未取走该事件即被丢弃，
    /// 导致终态 hook（如 herdr `release-agent`）不执行。直投绕过该竞态。
    async fn publish_shutdown_session_end(&self) {
        let event = HookEvent {
            context: HookContext {
                schema: VISP_HOOK_SCHEMA,
                hook_event_name: HookEventName::SessionEnd,
                session_id: String::new(),
                cwd: hook_cwd(),
                source: SessionSource::Startup,
                origin: Origin::Other,
                seq: None,
            },
            payload: HookPayload::SessionEnd(SessionEndPayload {
                reason: "shutdown".to_string(),
                exit_code: Some(0),
            }),
        };
        self.hook_drain.emit_terminal(event).await;
    }

    /// 发布会话删除 `SessionEnd`（设计 §6.4：`delete_session` 成功后）。
    ///
    /// `reason="delete"`、`exit_code=None`（设计 §6.2）。终止态下跳过。
    fn publish_session_deleted(&self, session_id: &str) {
        let event = HookEvent {
            context: HookContext {
                schema: VISP_HOOK_SCHEMA,
                hook_event_name: HookEventName::SessionEnd,
                session_id: session_id.to_string(),
                cwd: hook_cwd(),
                source: SessionSource::Startup,
                origin: Origin::Other,
                seq: None,
            },
            payload: HookPayload::SessionEnd(SessionEndPayload {
                reason: "delete".to_string(),
                exit_code: None,
            }),
        };
        self.bus.publish(BusEvent::Hook(event));
    }

    /// Phase 5: lazy-load a CodeGraph for a project path.
    /// Triggers background build_full on first access.
    async fn get_codegraph(&self, project_path: &str) -> Result<Arc<CodeGraph>, Status> {
        let map = self.codegraphs.read().await;
        if let Some(cg) = map.get(project_path) {
            return Ok(cg.clone());
        }
        drop(map);

        let mut cg = CodeGraph::open(Path::new(project_path))
            .map_err(|e| Status::internal(format!("codegraph open: {e}")))?;

        // Start file watcher for incremental indexing
        if let Err(e) = cg
            .start_watching(
                Path::new(project_path),
                visp_codegraph::index::CodeGraphConfig::default(),
            )
            .await
        {
            tracing::warn!("codegraph watcher start failed for {project_path}: {e}");
        }

        let cg = Arc::new(cg);

        // Background full index build (incremental updates will come via watcher)
        let bg = cg.clone();
        let pp = project_path.to_owned();
        let config = visp_codegraph::index::CodeGraphConfig::default();
        tokio::spawn(async move {
            if let Err(e) = bg.build_full(Path::new(&pp), &config).await {
                tracing::warn!("codegraph build_full failed for {pp}: {e}");
            }
        });

        let mut map = self.codegraphs.write().await;
        map.insert(project_path.to_owned(), cg.clone());
        Ok(cg)
    }
}

// ── trait implementation ──────────────────────────────────────────────────────

#[tonic::async_trait]
// tonic 的 gRPC trait 方法返回 Result<_, tonic::Status>（约 176 字节），
// 触发 clippy::result_large_err（CI 以 -D warnings 运行）。
#[allow(clippy::result_large_err)]
impl CoderDaemon for CoderDaemonService {
    type ChatStream = ResponseStream;

    async fn create_session(
        &self,
        request: Request<proto::CreateSessionRequest>,
    ) -> Result<Response<proto::Session>, Status> {
        let req = request.into_inner();
        // 从客户端配置开始，用 daemon 默认值合并未设置的字段（visp_config）
        let mut config =
            visp_config::merge_session_config(req.config.as_ref(), &self.daemon_config);
        // merge_session_config 不处理 langfuse 与哨兵值回填，这里用 daemon 默认值补齐
        config.langfuse_enabled = self.default_llm_config.langfuse_enabled;
        config.langfuse_session_id = None;
        config.langfuse_trace_name = None;
        config.langfuse_user_id = self.default_llm_config.langfuse_user_id.clone();
        config.langfuse_tags = self.default_llm_config.langfuse_tags.clone();
        config.langfuse_environment = self.default_llm_config.langfuse_environment.clone();
        config.langfuse_release = self.default_llm_config.langfuse_release.clone();
        config.langfuse_version = self.default_llm_config.langfuse_version.clone();
        config.langfuse_public = self.default_llm_config.langfuse_public;
        config.langfuse_metadata = self.default_llm_config.langfuse_metadata.clone();
        config.langfuse_capture_input = self.default_llm_config.langfuse_capture_input;
        config.langfuse_capture_output = self.default_llm_config.langfuse_capture_output;
        config.langfuse_capture_max_chars = self.default_llm_config.langfuse_capture_max_chars;
        config.langfuse_redact_secrets = self.default_llm_config.langfuse_redact_secrets;
        if config.max_output_tokens == LlmConfig::default().max_output_tokens {
            config.max_output_tokens = self.default_llm_config.max_output_tokens;
        }
        if config.max_context_tokens == LlmConfig::default().max_context_tokens {
            config.max_context_tokens = self.default_llm_config.max_context_tokens;
        }
        if (config.temperature - LlmConfig::default().temperature).abs() < f64::EPSILON {
            config.temperature = self.default_llm_config.temperature;
        }
        // Inject project_path into config.extra so providers can save base64 images
        config
            .extra
            .insert("project_path".into(), req.project_path.clone());
        let session = self
            .session_mgr
            .create(Path::new(&req.project_path), config)
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(session_to_proto(
            &session,
            &self.available_models,
            &self.model_config_keys,
            &self.model_configs,
        )))
    }

    async fn list_sessions(
        &self,
        _request: Request<()>,
    ) -> Result<Response<proto::ListSessionsResponse>, Status> {
        let sessions = self
            .session_mgr
            .list()
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(proto::ListSessionsResponse {
            sessions: sessions
                .iter()
                .filter(|s| s.parent_id.is_none())
                .map(|s| {
                    session_to_proto(
                        s,
                        &self.available_models,
                        &self.model_config_keys,
                        &self.model_configs,
                    )
                })
                .collect(),
        }))
    }

    async fn get_session(
        &self,
        request: Request<proto::GetSessionRequest>,
    ) -> Result<Response<proto::Session>, Status> {
        let session_id = request.into_inner().session_id;

        // Step 1: Exact match
        if let Ok(session) = self.session_mgr.get(&session_id) {
            return Ok(Response::new(session_to_proto(
                &session,
                &self.available_models,
                &self.model_config_keys,
                &self.model_configs,
            )));
        }

        // Step 2: Prefix matching
        let sessions = self
            .session_mgr
            .list()
            .map_err(|e| Status::internal(e.to_string()))?;

        let matched: Vec<_> = sessions
            .iter()
            .filter(|s| s.id.starts_with(&session_id))
            .collect();

        match matched.len() {
            0 => Err(Status::not_found("Session not found")),
            1 => Ok(Response::new(session_to_proto(
                matched[0],
                &self.available_models,
                &self.model_config_keys,
                &self.model_configs,
            ))),
            _ => Err(Status::invalid_argument("Ambiguous session prefix")),
        }
    }

    async fn delete_session(
        &self,
        request: Request<proto::DeleteSessionRequest>,
    ) -> Result<Response<()>, Status> {
        let session_id = request.into_inner().session_id;
        self.session_mgr
            .delete(&session_id)
            .map_err(|e| Status::internal(e.to_string()))?;
        // 索引生命周期跟随会话：删除成功后丢弃该会话的剪裁状态（P0-2）。
        self.context_trimmer.remove_session(&session_id);
        // 删除成功后发布会话级 `SessionEnd`（设计 §6.4）；终止态下跳过（幂等抑制）。
        if !self.is_shutting_down() {
            self.publish_session_deleted(&session_id);
        }
        Ok(Response::new(()))
    }

    async fn chat(
        &self,
        request: Request<Streaming<proto::ClientMessage>>,
    ) -> Result<Response<Self::ChatStream>, Status> {
        let mut in_stream = request.into_inner();
        let (tx, rx) = mpsc::channel::<Result<proto::ServerMessage, Status>>(128);

        // 断线期间产生的提问也要能被 JoinSession 检测并重发（P1-17）。
        self.ensure_pending_registrar();

        // 每连接独立订阅事件总线（无 take，重连天然允许）。
        let bus_rx = self.bus.subscribe();

        // Clone channels for the two forwarding tasks
        let client_tx = self.client_tx.clone();
        let response_tx = tx.clone();
        let session_mgr = self.session_mgr.clone();
        let daemon_config = self.daemon_config.clone();
        // 手动 `/compact` 在 inbound 任务内执行：共享 provider 与压缩互斥。
        let provider_handle = self.provider.clone();
        // 按会话 model key 精确取 provider（手动 `/compact` 使用）。
        let providers_handle = self.providers.clone();
        let compaction_guard = compaction_guard().clone();
        // ConfigUpdate 成功后的旁路快照捕获（见 `SnapshotCapture`）。
        let snapshot_capture = Arc::new(SnapshotCapture {
            daemon_config: daemon_config.clone(),
            tool_registry: self.tool_registry.clone(),
            rule_engine: self.rule_engine.clone(),
            reload_core: self.reload_core.clone(),
            tracker: self.snapshot_tracker.clone(),
        });

        // 连接级回放状态：inbound 登记目标 session，outbound 在 Lagged 时增量回放。
        let replay_state = Arc::new(Mutex::new(ReplayState::new(LAGGED_REPLAY_THROTTLE)));
        let replay_state_inbound = replay_state.clone();

        // daemon 全局 pending 查询表：断线后仍保留回传通道，重连 JoinSession
        // 才能重发 pending 提问/审批（P1-17）。
        let pending_queries = self.pending_queries.clone();

        // ── Inbound: CLI → Orchestrator / Pending Queries ──
        let pending_inbound = pending_queries.clone();
        let response_tx_inbound = response_tx.clone();
        // `PermissionResult` 发射点需要总线与终止态标记（设计 §6.4）。
        let bus_inbound = self.bus.clone();
        let shutting_down_inbound = self.shutting_down.clone();
        tokio::spawn(async move {
            while let Some(msg_result) = in_stream.next().await {
                let msg = match msg_result {
                    Ok(m) => m,
                    Err(_) => break,
                };
                match msg.payload {
                    Some(proto::client_message::Payload::UserInput(input)) => {
                        let session_id = input.session_id;
                        // 受理守卫（设计 §5.6 / G1）：分类必须排在斜杠命令解析之前。
                        // 非主会话（有 parent_id）→ 拒绝（SessionNotActive，保持现状）；
                        // 主会话存在在途循环令牌 → 忙拒绝（SessionBusy）；其余受理。
                        // 判据只用 `has_inflight_loop`，不看 `status`；被拒路径零副作用。
                        let decision = match session_mgr.get(&session_id) {
                            Ok(s) => decide_user_input(
                                s.parent_id.is_none(),
                                session_mgr.has_inflight_loop(&session_id),
                            ),
                            Err(_) => UserInputDecision::RejectNotActive,
                        };
                        if decision == UserInputDecision::Accept {
                            // Intercept daemon-side slash commands and either
                            // replace the prompt (for /init) or execute file
                            // operations (for /init-agent, /init-skill).
                            let cmd = visp_command::parse(&input.text);
                            // 手动压缩：受理守卫之后、斜杠解析分派之前拦截。
                            // 会话空闲时复用自动压缩执行器（跳过 trigger 判定）。
                            if cmd == visp_command::Command::Compact {
                                handle_compact_command(
                                    &session_mgr,
                                    &provider_handle,
                                    &providers_handle,
                                    &compaction_guard,
                                    &daemon_config,
                                    &response_tx_inbound,
                                    &session_id,
                                )
                                .await;
                                continue;
                            }
                            match visp_command::resolve(
                                &cmd,
                                &session_mgr
                                    .get(&session_id)
                                    .ok()
                                    .map(|s| s.project_path.clone())
                                    .unwrap_or_default(),
                            ) {
                                Ok(action) => {
                                    match action {
                                        visp_command::CommandAction::Prompt(prompt) => {
                                            // Forward the prompt to the LLM.
                                            // Side-effect: ensure .visp dirs exist.
                                            if let Ok(session) = session_mgr.get(&session_id) {
                                                let visp_dir = session.project_path.join(".visp");
                                                for sub in ["rules", "skills"] {
                                                    let _ =
                                                        std::fs::create_dir_all(visp_dir.join(sub));
                                                }
                                            }
                                            let cli_msg = visp_agent::orchestrator::ClientMessage::UserInput {
                                                session_id,
                                                text: prompt,
                                            };
                                            if client_tx.send(cli_msg).await.is_err() {
                                                break;
                                            }
                                        }
                                        visp_command::CommandAction::WriteFile {
                                            path,
                                            content,
                                        } => {
                                            // Write file and send status back.
                                            let parent = path.parent().unwrap();
                                            if let Err(e) = std::fs::create_dir_all(parent) {
                                                let err_msg = session_error_msg(
                                                    "FileWriteError",
                                                    &format!("Failed to create directory: {e}"),
                                                    &session_id,
                                                );
                                                let _ = response_tx_inbound.send(Ok(err_msg)).await;
                                            } else if let Err(e) = std::fs::write(&path, &content) {
                                                let err_msg = session_error_msg(
                                                    "FileWriteError",
                                                    &format!("Failed to write file: {e}"),
                                                    &session_id,
                                                );
                                                let _ = response_tx_inbound.send(Ok(err_msg)).await;
                                            } else {
                                                let msg = proto::ServerMessage {
                                                    payload: Some(proto::server_message::Payload::StatusUpdate(
                                                        proto::StatusUpdate {
                                                            session_id: session_id.clone(),
                                                            message: format!("Created {}", path.display()),
                                                            agent_name: String::new(),
                                                            user_inputs: vec![],
                                                            view_only: false,
                                                        },
                                                    )),
                                                };
                                                let _ = response_tx_inbound.send(Ok(msg)).await;
                                            }
                                        }
                                        visp_command::CommandAction::None => {
                                            // Not a daemon command — forward as-is.
                                            let cli_msg = visp_agent::orchestrator::ClientMessage::UserInput {
                                                session_id,
                                                text: input.text,
                                            };
                                            if client_tx.send(cli_msg).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                Err(err_msg) => {
                                    // resolve returned an error (e.g. invalid name, file exists)
                                    let err_msg =
                                        session_error_msg("CommandError", &err_msg, &session_id);
                                    let _ = response_tx_inbound.send(Ok(err_msg)).await;
                                }
                            }
                        } else {
                            // 被拒路径零副作用：不改 status、不移除令牌、不解析命令、不转发。
                            let (code, message) = match decision {
                                UserInputDecision::RejectBusy => {
                                    (SESSION_BUSY_CODE, SESSION_BUSY_MESSAGE.to_string())
                                }
                                // RejectNotActive（含未知会话）保持现状文案。
                                _ => (
                                    SESSION_NOT_ACTIVE_CODE,
                                    format!(
                                        "Session {} is not active",
                                        &session_id[..session_id.len().min(8)]
                                    ),
                                ),
                            };
                            let err_msg = session_error_msg(code, &message, &session_id);
                            let _ = response_tx_inbound.send(Ok(err_msg)).await;
                        }
                    }
                    Some(proto::client_message::Payload::UserResponse(resp)) => {
                        let query_id = resp.query_id;
                        let text = resp.text;
                        let selected_index = resp.selected_index;

                        // P2-24：空/纯空白 Other 回答 = 取消提问。命中 Question 时向
                        // 该 session 发取消信号，不把空回答送进 agent loop（否则会落库
                        // 空 User 消息）；审批类查询的空 -1 是「中断」，走原路由（P1-14）。
                        if selected_index < 0 && text.trim().is_empty() {
                            match pending_query_kind(&pending_inbound, &query_id) {
                                Some(PermissionKind::Question) => {
                                    if let Some(session_id) = take_blank_other_answer_cancel(
                                        &bus_inbound,
                                        &pending_inbound,
                                        &shutting_down_inbound,
                                        &query_id,
                                    ) {
                                        let cli_msg =
                                            visp_agent::orchestrator::ClientMessage::Cancel {
                                                session_id,
                                            };
                                        if client_tx.send(cli_msg).await.is_err() {
                                            break;
                                        }
                                    }
                                    continue;
                                }
                                Some(PermissionKind::Approval) => {}
                                // 过期/未知响应：不回填空回答（不存在等待者，
                                // 丢弃以避免任何落库路径）。
                                None => continue,
                            }
                        }

                        // 先路由 daemon 侧 pending 查询（直达等待中的 agent loop）；
                        // 命中的单一发布点在此发出 `PermissionResult`（设计 §6.4）。
                        let responded = route_daemon_user_response(
                            &bus_inbound,
                            &pending_inbound,
                            &shutting_down_inbound,
                            &query_id,
                            selected_index,
                            &text,
                        );
                        if !responded {
                            // 未命中：过期/外部响应，回退 orchestrator（不发布 hook 事件）。
                            let cli_msg =
                                visp_agent::orchestrator::ClientMessage::UserQueryResponse {
                                    query_id,
                                    selected_index,
                                    text,
                                };
                            if client_tx.send(cli_msg).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(proto::client_message::Payload::Cancel(cancel)) => {
                        let cli_msg = visp_agent::orchestrator::ClientMessage::Cancel {
                            session_id: cancel.session_id,
                        };
                        if client_tx.send(cli_msg).await.is_err() {
                            break;
                        }
                    }
                    Some(proto::client_message::Payload::ConfigUpdate(update)) => {
                        match apply_config_update(
                            &session_mgr,
                            &daemon_config,
                            &update,
                            Some(&snapshot_capture),
                        )
                        .await
                        {
                            Ok(()) => {
                                let msg = proto::ServerMessage {
                                    payload: Some(proto::server_message::Payload::StatusUpdate(
                                        proto::StatusUpdate {
                                            session_id: update.session_id,
                                            message: "Configuration updated".into(),
                                            user_inputs: vec![],
                                            agent_name: String::new(),
                                            view_only: false,
                                        },
                                    )),
                                };
                                let _ = response_tx_inbound.send(Ok(msg)).await;
                            }
                            Err(message) => {
                                let err_msg = session_error_msg(
                                    "ConfigUpdateFailed",
                                    &message,
                                    &update.session_id,
                                );
                                let _ = response_tx_inbound.send(Ok(err_msg)).await;
                            }
                        }
                    }
                    Some(proto::client_message::Payload::JoinSession(join)) => {
                        let session_id = join.session_id;
                        // 登记目标 session 与已回放水位：本次 join 将回放完整历史，
                        // 后续 Lagged 只做增量回放，避免与已收帧重复。
                        let join_history_len = session_mgr
                            .get(&session_id)
                            .map(|s| s.history.len())
                            .unwrap_or(0);
                        replay_state_inbound
                            .lock()
                            .unwrap()
                            .set_target(&session_id, join_history_len);
                        let user_inputs: Vec<String> = match session_mgr.get(&session_id) {
                            Ok(session) => session
                                .history
                                .iter()
                                .filter(|m| {
                                    m.role == Role::User
                                        && !m.skip_context
                                        && !m.content.trim().is_empty()
                                })
                                .map(|m| m.content.clone())
                                .collect(),
                            Err(_) => vec![],
                        };
                        // pending 问题随后会以实时 UserQuery 重发，回放时跳过
                        // 其只读 notice，避免同一问题展示两次（P1-17）。
                        let pending_messages =
                            pending_query_messages(&pending_inbound, &session_id);

                        // ── Step 1: Send StatusUpdate with user inputs ──
                        {
                            let msg = proto::ServerMessage {
                                payload: Some(proto::server_message::Payload::StatusUpdate(
                                    proto::StatusUpdate {
                                        session_id: session_id.clone(),
                                        message: format!(
                                            "Joined session {}",
                                            &session_id[..session_id.len().min(8)]
                                        ),
                                        user_inputs,
                                        agent_name: String::new(),
                                        view_only: false,
                                    },
                                )),
                            };
                            let _ = response_tx_inbound.send(Ok(msg)).await;
                        }

                        // ── Step 2: Replay full conversation history ──
                        // 父 tool_call_id → 子 session id：把历史 agent 调用还原为 AgentCall。
                        let child_bindings = child_session_bindings(&session_mgr, &session_id);
                        // 审批决策（按 tool_call_id 索引），回放 ToolResult 前先发 notice。
                        let approvals = approvals_by_call_id(&session_mgr, &session_id);
                        let mut matched_approvals = std::collections::HashSet::new();
                        if let Ok(session) = session_mgr.get(&session_id) {
                            for msg in &session.history {
                                match msg.role {
                                    Role::Assistant => {
                                        // Send text content
                                        if !msg.content.is_empty() {
                                            let td_msg = proto::ServerMessage {
                                                payload: Some(
                                                    proto::server_message::Payload::TextDelta(
                                                        proto::TextDelta {
                                                            delta: msg.content.clone(),
                                                            session_id: session_id.clone(),
                                                            agent_name: String::new(),
                                                        },
                                                    ),
                                                ),
                                            };
                                            if response_tx_inbound.send(Ok(td_msg)).await.is_err() {
                                                break;
                                            }
                                        }
                                        // UserQuery 回放：紧跟普通文本之后，只读展示，不弹交互框。
                                        // pending 问题会重发为实时帧，跳过其只读 notice。
                                        if let Some(notice) = user_query_notice(msg, &session_id) {
                                            let carried_pending =
                                                msg.user_query.as_ref().is_some_and(|q| {
                                                    pending_messages.contains(&q.message)
                                                });
                                            if !carried_pending
                                                && response_tx_inbound
                                                    .send(Ok(notice))
                                                    .await
                                                    .is_err()
                                            {
                                                break;
                                            }
                                        }
                                        // Send UsageInfo if token data available
                                        // （置于 ToolCall 帧之前：与实时路径顺序一致，
                                        // TUI 在 ToolCall 帧 flush 中间块时消费该帧，
                                        // 为块追加统计行）
                                        if let Some(input_tokens) = msg.actual_tokens_input {
                                            let ui_msg = proto::ServerMessage {
                                                payload: Some(
                                                    proto::server_message::Payload::UsageInfo(
                                                        proto::UsageInfo {
                                                            input_tokens,
                                                            output_tokens: msg
                                                                .actual_tokens_output
                                                                .unwrap_or(0),
                                                            tool_calls: msg
                                                                .tool_call_count
                                                                .unwrap_or(0),
                                                            cache_creation_input_tokens: msg
                                                                .actual_cache_write
                                                                .unwrap_or(0),
                                                            cache_read_input_tokens: msg
                                                                .actual_cache_read
                                                                .unwrap_or(0),
                                                            cost: msg.actual_cost.unwrap_or(0.0),
                                                            session_id: session_id.clone(),
                                                        },
                                                    ),
                                                ),
                                            };
                                            let _ = response_tx_inbound.send(Ok(ui_msg)).await;
                                        }
                                        // Send tool calls
                                        if let Some(tool_calls) = &msg.tool_calls {
                                            for tc in tool_calls {
                                                let tc_msg = proto::ServerMessage {
                                                    payload: Some(
                                                        proto::server_message::Payload::ToolCall(
                                                            proto::ToolCall {
                                                                call_id: tc.id.clone(),
                                                                tool_name: tc.name.clone(),
                                                                arguments: tc.arguments.clone(),
                                                                session_id: session_id.clone(),
                                                                agent_name: String::new(),
                                                                sub_session_id: child_bindings
                                                                    .get(&tc.id)
                                                                    .cloned()
                                                                    .unwrap_or_default(),
                                                            },
                                                        ),
                                                    ),
                                                };
                                                if response_tx_inbound
                                                    .send(Ok(tc_msg))
                                                    .await
                                                    .is_err()
                                                {
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    Role::System => {
                                        // 压缩回显的 system 段（`skip_context`）以
                                        // 独立 assistant 块回放，首行补展示标题。
                                        if !msg.content.is_empty() {
                                            let delta = if msg.skip_context {
                                                format!(
                                                    "{}\n{}",
                                                    SUMMARY_SYSTEM_ECHO_TITLE, msg.content
                                                )
                                            } else {
                                                msg.content.clone()
                                            };
                                            let td_msg = proto::ServerMessage {
                                                payload: Some(
                                                    proto::server_message::Payload::TextDelta(
                                                        proto::TextDelta {
                                                            delta,
                                                            session_id: session_id.clone(),
                                                            agent_name: String::new(),
                                                        },
                                                    ),
                                                ),
                                            };
                                            if response_tx_inbound.send(Ok(td_msg)).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                    Role::Tool => {
                                        let call_id = msg.tool_call_id.clone().unwrap_or_default();
                                        // 先发审批 notice，再发 ToolResult。
                                        if !call_id.is_empty()
                                            && let Some(rec) = approvals.get(&call_id)
                                        {
                                            matched_approvals.insert(call_id.clone());
                                            if response_tx_inbound
                                                .send(Ok(approval_decision_notice(
                                                    rec,
                                                    &session_id,
                                                )))
                                                .await
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                        let tr_msg = proto::ServerMessage {
                                            payload: Some(
                                                proto::server_message::Payload::ToolResult(
                                                    proto::ToolResult {
                                                        call_id,
                                                        tool_name: String::new(),
                                                        content: msg.content.clone(),
                                                        is_error: msg
                                                            .tool_result_is_error
                                                            .unwrap_or(
                                                                msg.kind == MessageType::Error,
                                                            ),
                                                        session_id: session_id.clone(),
                                                        agent_name: String::new(),
                                                    },
                                                ),
                                            ),
                                        };
                                        if response_tx_inbound.send(Ok(tr_msg)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Role::User => {
                                        let um_msg = proto::ServerMessage {
                                            payload: Some(
                                                proto::server_message::Payload::UserMessage(
                                                    proto::UserMessage {
                                                        content: msg.content.clone(),
                                                        session_id: session_id.clone(),
                                                    },
                                                ),
                                            ),
                                        };
                                        if response_tx_inbound.send(Ok(um_msg)).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }

                            // 补发没有匹配到 ToolResult 的审批决策（如工具被取消、结果未落库）。
                            // 全量回放，按 (created_at, tool_call_id) 排序保证确定性。
                            let mut leftovers: Vec<&ApprovalRecord> = approvals
                                .iter()
                                .filter(|(call_id, _)| !matched_approvals.contains(*call_id))
                                .map(|(_, rec)| rec)
                                .collect();
                            leftovers.sort_by(|a, b| {
                                a.created_at
                                    .cmp(&b.created_at)
                                    .then_with(|| a.tool_call_id.cmp(&b.tool_call_id))
                            });
                            for rec in leftovers {
                                if response_tx_inbound
                                    .send(Ok(approval_decision_notice(rec, &session_id)))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }

                            // Send Done to flush streaming text
                            let done_msg = proto::ServerMessage {
                                payload: Some(proto::server_message::Payload::Done(proto::Done {
                                    session_id: session_id.clone(),
                                })),
                            };
                            let _ = response_tx_inbound.send(Ok(done_msg)).await;

                            // ── Step 3: Replay descendant sessions (BFS) ──
                            let descendants = collect_descendants(&session_mgr, &session_id);
                            let total = descendants.len();
                            let limited: &[visp_core::session::Session] =
                                &descendants[..total.min(DESCENDANT_SOFT_LIMIT)];
                            // 如果 collected 数量达到软上限则提示超限
                            if total >= DESCENDANT_SOFT_LIMIT {
                                let warn_msg = proto::ServerMessage {
                                    payload: Some(proto::server_message::Payload::TextDelta(
                                        proto::TextDelta {
                                            delta: format!(
                                                "⚠️ Session has {total} descendants, showing first {}",
                                                DESCENDANT_SOFT_LIMIT
                                            ),
                                            session_id: session_id.clone(),
                                            agent_name: String::new(),
                                        },
                                    )),
                                };
                                let _ = response_tx_inbound.send(Ok(warn_msg)).await;
                            }
                            for child_session in limited {
                                let child_bindings =
                                    child_session_bindings(&session_mgr, &child_session.id);
                                let child_approvals =
                                    approvals_by_call_id(&session_mgr, &child_session.id);
                                if replay_session_history_with_bindings(
                                    &response_tx_inbound,
                                    child_session,
                                    &child_bindings,
                                    &child_approvals,
                                )
                                .await
                                .is_err()
                                {
                                    break;
                                }
                            }

                            // ── Step 4: 重发本 session 的 pending 提问/审批 ──
                            // 实时帧格式与 query_id 不变，TUI 重建可交互 confirm，
                            // 应答仍经原回传通道送达等待中的 agent loop（P1-17）。
                            for pending_msg in
                                pending_user_query_frames(&pending_inbound, &session_id)
                            {
                                if response_tx_inbound.send(Ok(pending_msg)).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

        // ── Outbound: Orchestrator → CLI ──
        spawn_outbound(
            bus_rx,
            response_tx,
            pending_queries.clone(),
            self.session_mgr.clone(),
            replay_state,
        );

        let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
        Ok(Response::new(Box::pin(stream) as Self::ChatStream))
    }

    async fn read_file(
        &self,
        request: Request<proto::ReadFileRequest>,
    ) -> Result<Response<proto::ReadFileResponse>, Status> {
        let req = request.into_inner();
        let path = req.path.clone();

        let working_dir = self
            .session_mgr
            .get(&req.session_id)
            .map(|s| s.project_path.clone())
            .unwrap_or_else(|_| std::path::PathBuf::from("."));

        let ctx = ToolContext {
            working_dir,
            session_id: Some(req.session_id),
            permission_rules: None,
            global_tx: None,
            visp_trace_id: None,
            iter_span_w3c_id: None,
        };

        let mut args = serde_json::json!({ "path": path });
        if let Some(start_line) = req.start_line {
            args["start_line"] = serde_json::json!(start_line);
        }
        if let Some(end_line) = req.end_line {
            args["end_line"] = serde_json::json!(end_line);
        }

        let result = self
            .tool_registry
            .execute("read_file", args, &ctx)
            .await
            .ok_or_else(|| Status::internal("Tool 'read_file' not found"))?;

        if result.is_error {
            return Err(Status::internal(result.content));
        }

        Ok(Response::new(proto::ReadFileResponse {
            content: result.content,
            path: req.path,
        }))
    }

    async fn search_symbols(
        &self,
        request: Request<proto::SearchSymbolsRequest>,
    ) -> Result<Response<proto::SearchSymbolsResponse>, Status> {
        let req = request.into_inner();
        let project_path = req.project_path;
        let query = req.query;
        let limit = if req.limit <= 0 {
            20
        } else {
            req.limit as usize
        };

        let cg = self.get_codegraph(&project_path).await?;
        let symbols = cg.search(&query, limit).map_err(Status::internal)?;

        Ok(Response::new(proto::SearchSymbolsResponse {
            symbols: symbols
                .into_iter()
                .map(|s| proto::SymbolInfo {
                    name: s.name,
                    kind: s.kind,
                    file_path: s.file_path,
                    line: s.line,
                    column: s.column,
                    signature: s.signature.unwrap_or_default(),
                })
                .collect(),
        }))
    }

    async fn get_symbol_details(
        &self,
        request: Request<proto::GetSymbolDetailsRequest>,
    ) -> Result<Response<proto::SymbolDetails>, Status> {
        let req = request.into_inner();
        let project_path = req.project_path;
        let symbol_name = req.symbol_name;

        let cg = self.get_codegraph(&project_path).await?;
        let mut details = cg.get_details(&symbol_name).map_err(Status::internal)?;

        let d = details
            .drain(..)
            .next()
            .ok_or_else(|| Status::not_found(format!("Symbol '{symbol_name}' not found")))?;

        Ok(Response::new(proto::SymbolDetails {
            name: d.name,
            kind: d.kind,
            file_path: d.file_path,
            line: d.line,
            column: d.column,
            signature: d.signature.unwrap_or_default(),
            docstring: d.docstring.unwrap_or_default(),
            source: d.source,
            callers: d.callers,
            callees: d.callees,
        }))
    }

    async fn health_check(
        &self,
        _request: Request<()>,
    ) -> Result<Response<proto::HealthStatus>, Status> {
        let uptime = self.start_time.elapsed().as_secs();
        Ok(Response::new(proto::HealthStatus {
            alive: true,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_seconds: uptime,
        }))
    }

    /// 显式 `/reload`：调用共享 reload 核心的显式入口（rules/skills/agents +
    /// system_prompt 回执），把逐项结果映射为 proto 响应。
    ///
    /// 部分成功是常态：含失败条目时仍返回正常响应（设计 §3）。核心显式入口不
    /// 返回 `Result`，本 handler 不存在可上报的不可恢复异常，故不产生 gRPC error。
    async fn reload_config(
        &self,
        _request: Request<proto::ReloadConfigRequest>,
    ) -> Result<Response<proto::ReloadConfigResponse>, Status> {
        let items = self.reload_core.reload_all().await;

        // `rule_engine` 由 reload 核心持有同一 `Arc` 完成实际重载；此处读取以记录
        // 重载后生效的规则规模（可观测性），并确保该字段在生产路径被真实使用。
        tracing::debug!(
            active_rules_bytes = self.rule_engine.get_active_rules().len(),
            "reload_config applied"
        );

        Ok(Response::new(proto::ReloadConfigResponse {
            results: items.iter().map(reload_item_to_proto).collect(),
        }))
    }

    /// 只读 hook 诊断：五类计数 + 生效规则摘要（设计 §15）。
    ///
    /// 不改变任何运行时状态；`project` 字段一期预留（daemon 仅维护单项目运行时）。
    async fn get_hook_stats(
        &self,
        request: Request<proto::GetHookStatsRequest>,
    ) -> Result<Response<proto::HookStatsResponse>, Status> {
        let req = request.into_inner();
        if !req.project.is_empty() {
            tracing::debug!(
                project = %req.project,
                "GetHookStats project filter ignored (single-project runtime)"
            );
        }
        let snapshot = self.hook_stats.hook_stats();
        Ok(Response::new(proto::HookStatsResponse {
            emitted: snapshot.emitted,
            dropped: snapshot.dropped,
            executed: snapshot.executed,
            failed: snapshot.failed,
            timed_out: snapshot.timed_out,
            rules: snapshot
                .rules
                .iter()
                .map(|rule| proto::HookRuleSummary {
                    id: rule.id.clone(),
                    scope: rule.scope_str().to_string(),
                    enabled: rule.enabled,
                })
                .collect(),
        }))
    }

    async fn shutdown(
        &self,
        _request: Request<proto::ShutdownRequest>,
    ) -> Result<Response<()>, Status> {
        // 一次性终态动作（SessionEnd / drain / cancel）只在首次关停执行；
        // 重复调用退化为幂等兜底清理（设计 D13）。
        if self.begin_shutdown() {
            tracing::info!("shutdown requested, running graceful shutdown pipeline");

            // 1. 终态 SessionEnd：同步直投 hook 执行器（不经总线，规避关停竞态），
            //    此后 daemon 不再派发 hook 事件（终止态抑制）。
            self.publish_shutdown_session_end().await;

            // 2. 有界 drain：宿主自身应遵守 budget，调用方再加同长硬超时兜底。
            let drain = self.hook_drain.drain(HOOK_DRAIN_BUDGET);
            if tokio::time::timeout(HOOK_DRAIN_BUDGET, drain)
                .await
                .is_err()
            {
                tracing::warn!(
                    budget_ms = HOOK_DRAIN_BUDGET.as_millis(),
                    "hook drain exceeded budget, proceeding with shutdown"
                );
            }

            // 3. 取消在飞 agent（通道可能已满/接收端已退出，尽力而为）。
            if let Err(error) = self
                .cancel_tx
                .try_send(visp_agent::orchestrator::CancelSignal)
            {
                tracing::warn!(%error, "cancel signal not delivered on shutdown");
            }
        }

        // 4. 关停 MCP（幂等，重复调用无副作用）。
        tracing::info!("shutdown requested, stopping MCP servers");
        self.mcp_manager.shutdown_all().await;

        // 5. 唤醒 daemon main 执行进程级清理（watcher.stop / MCP / server.abort）。
        self.shutdown_notify.notify_one();
        Ok(Response::new(()))
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// 模型切换成功后的旁路快照捕获依赖（`ConfigUpdate` 用）。
///
/// 与启动期捕获（`main.rs` 8.7.6）同构：`SessionManager` 独占主连接，
/// 这里为一次性旁路写入另开短生命周期 `SqliteSessionStore` 连接。
struct SnapshotCapture {
    daemon_config: Arc<DaemonConfig>,
    tool_registry: Arc<ToolRegistry>,
    rule_engine: Arc<RuleEngine>,
    reload_core: Arc<ReloadCore>,
    /// 捕获成功后登记，供 reload 后重捕。
    tracker: Arc<SnapshotTracker>,
}

impl SnapshotCapture {
    /// 按 `(provider, model, cwd)` 在后台 capture 一份快照（fire-and-forget）。
    ///
    /// 纯旁路观测：memory 驱动无持久化目标直接跳过；捕获（含最长 30s 的探测
    /// LLM 调用）在独立 task 中进行，`ConfigUpdate` 的 gRPC 响应不再等待它。
    /// 任何失败只 `warn`。
    fn capture(&self, working_dir: &Path, llm: &LlmConfig) {
        if self.daemon_config.storage.driver != "sqlite" {
            return;
        }
        let store = match SqliteSessionStore::open(&self.daemon_config.storage.path) {
            Ok(store) => store,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "skip prompt snapshot on model switch: open store failed"
                );
                return;
            }
        };
        let agent_registry = self.reload_core.agent_registry_snapshot();
        let provider =
            visp_daemon::prompt_snapshot::resolve_snapshot_provider(&self.daemon_config, llm);
        if provider.is_none() {
            tracing::warn!(
                model = %llm.model,
                "no provider resolved for prompt snapshot; tokens will be NULL"
            );
        }
        let deps = visp_daemon::prompt_snapshot::SnapshotDeps::from_config(
            Arc::new(store),
            self.tool_registry.clone(),
            self.rule_engine.clone(),
            &agent_registry,
            working_dir,
            llm,
            provider,
        );
        // detach：drop JoinHandle，ConfigUpdate 响应不等待捕获完成。
        drop(visp_daemon::prompt_snapshot::spawn_snapshot_capture(
            deps,
            llm.clone(),
            self.tracker.clone(),
        ));
    }
}

/// 应用一条 `ConfigUpdate`，成功后旁路捕获 prompt 快照。
///
/// 更新失败返回 `Err(message)`，调用方回 `ConfigUpdateFailed`；快照捕获失败
/// 不影响返回值（旁路观测语义）。
async fn apply_config_update(
    session_mgr: &SessionManager,
    daemon_config: &DaemonConfig,
    update: &proto::ConfigUpdate,
    capture: Option<&SnapshotCapture>,
) -> Result<(), String> {
    let session_id = &update.session_id;

    // 获取当前 session 配置，在其基础上应用更新（保留 langfuse/use_tool 等字段）
    let current_config = session_mgr
        .get(session_id)
        .map(|s| s.config)
        .unwrap_or_default();

    // 用 visp_config 应用更新
    let mut final_config = if let Some(ref update_config) = update.config {
        visp_config::apply_config_update(&current_config, update_config, daemon_config)
    } else {
        current_config
    };

    // apply_config_update 不处理 per-model use_tool/image_generation 覆盖
    if let Some(ref update_config) = update.config
        && let Some(ref model_key) = update_config.model_key
        && let Some(mc) = daemon_config
            .llm
            .models
            .iter()
            .find(|mc| mc.matches_key(model_key))
    {
        final_config.use_tool = mc.use_tool.unwrap_or(true);
        final_config.image_generation = mc.image_generation.unwrap_or(false);
    }

    // Inject project_path from the existing session so providers
    // can continue to save base64 images after a config update.
    if let Ok(existing) = session_mgr.get(session_id) {
        final_config.extra.insert(
            "project_path".into(),
            existing.project_path.to_string_lossy().into_owned(),
        );
    }

    session_mgr
        .update_config(session_id, final_config)
        .map_err(|e| format!("Failed to update config: {e}"))?;

    // 更新成功后按「回读的会话配置」在后台捕获快照（快照 key 的 cwd 取会话项目
    // 目录，与 base 模板加载路径同源）。fire-and-forget：不阻塞本次响应。
    if let Some(capture) = capture
        && let Ok(updated) = session_mgr.get(session_id)
    {
        capture.capture(&updated.project_path, &updated.config);
    }

    Ok(())
}

/// hook 事件信封的 `cwd`：daemon 侧事实无固定工作目录，取进程当前目录。
fn hook_cwd() -> String {
    std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

/// 由 `UserResponse` 的 `selected_index`/`text` 推导 `PermissionResult.outcome`。
///
/// `-1` 在协议中承载两种语义（`visp.proto`：-1 = "Other" 自定义输入，`text` 为原文）；
/// agent_loop 亦以 `-1` 表达取消。故：非负索引或带文本的 -1 视为 `selected`，
/// 仅 -1 且文本为空视为 `cancelled`。
fn permission_outcome(selected_index: i32, text: &str) -> PermissionOutcome {
    if selected_index >= 0 || !text.is_empty() {
        PermissionOutcome::Selected
    } else {
        PermissionOutcome::Cancelled
    }
}

/// 发布 `PermissionResult`（设计 §6.4：daemon 响应路由成功后的**单一发布点**）。
fn publish_permission_result(
    bus: &EventBus,
    session_id: &str,
    query_id: &str,
    selected_index: i32,
    text: &str,
) {
    let event = HookEvent {
        context: HookContext {
            schema: VISP_HOOK_SCHEMA,
            hook_event_name: HookEventName::PermissionResult,
            session_id: session_id.to_string(),
            cwd: hook_cwd(),
            // daemon 侧无 `source`/`origin` 事实来源，沿用既有约定（唯一客户端为 TUI）。
            source: SessionSource::Startup,
            origin: Origin::Tui,
            seq: None,
        },
        payload: HookPayload::PermissionResult(PermissionResultPayload {
            query_id: query_id.to_string(),
            outcome: permission_outcome(selected_index, text),
            selected_index: selected_index as i64,
        }),
    };
    bus.publish(BusEvent::Hook(event));
}

/// 读取 pending 查询的类型（不消费条目）。
fn pending_query_kind(
    pending: &Mutex<HashMap<String, PendingQuery>>,
    query_id: &str,
) -> Option<PermissionKind> {
    pending.lock().unwrap().get(query_id).map(|q| q.kind)
}

/// P2-24：空/纯空白 Other 回答 = 取消提问。
///
/// 仅命中 pending 的 `Question` 时生效：移除条目并发布
/// `PermissionResult(Cancelled)`，返回 session_id 供调用方发送 Cancel。
/// 空回答不回填给 agent loop，因此不会落库空 User 消息。审批类查询的空 `-1`
/// 是「中断」语义（P1-14），返回 None 交给原路由继续处理。
fn take_blank_other_answer_cancel(
    bus: &EventBus,
    pending: &Mutex<HashMap<String, PendingQuery>>,
    shutting_down: &AtomicBool,
    query_id: &str,
) -> Option<String> {
    let entry = {
        let mut guard = pending.lock().unwrap();
        match guard.get(query_id) {
            Some(q) if q.kind == PermissionKind::Question => {}
            _ => return None,
        }
        guard.remove(query_id)?
    };
    if !shutting_down.load(Ordering::SeqCst) {
        publish_permission_result(bus, &entry.session_id, query_id, -1, "");
    }
    Some(entry.session_id)
}

/// 把一条 `UserResponse` 路由回 daemon 侧等待中的 agent loop（`pending` 命中），
/// 并在**路由成功后**发布一次 `PermissionResult`。
///
/// 返回 `true` 表示已在 daemon 层消费（命中），调用方**不得**再走 orchestrator 回退；
/// 返回 `false` 表示未命中（过期/外部响应），由调用方回退，且**不发布**任何 hook 事件。
///
/// 仅当 `try_send` 成功（确实送达等待者）才发布：通道已关闭/已满（等待者已退出）视为
/// 过期响应，不产生事实。终止态（`shutting_down`）下跳过发布（设计：`SessionEnd` 之后
/// 不再派发 hook 事件）。
fn route_daemon_user_response(
    bus: &EventBus,
    pending: &Mutex<HashMap<String, PendingQuery>>,
    shutting_down: &AtomicBool,
    query_id: &str,
    selected_index: i32,
    text: &str,
) -> bool {
    let entry = pending.lock().unwrap().remove(query_id);
    let Some(entry) = entry else {
        // 未命中：过期/外部响应，交由调用方回退，不发布。
        return false;
    };

    if entry
        .respond
        .try_send(UserQueryResult {
            selected_index,
            text: text.to_string(),
        })
        .is_err()
    {
        // 命中但送达失败（等待者已退出/通道满）：视为过期，既不发布也不回退。
        return true;
    }

    if !shutting_down.load(Ordering::SeqCst) {
        publish_permission_result(bus, &entry.session_id, query_id, selected_index, text);
    }
    true
}

/// 工具结果 → 剪裁索引记录器：daemon 级**单订阅者**（每个进程一个）。
///
/// 索引记账必须全局只发生一次：每个 Chat 连接各有独立 outbound 订阅者，若在
/// 那里记账，多客户端/重连会重复投递 `ToolCompleted`/`FileWritten`。因此单独
/// 订阅总线，由 main 在启动时装配一次。
///
/// 帧处理：
/// - `ToolCallRequest` → 缓存 `(session_id, call_id) → arguments`；
/// - `ToolCallResult` → 取出并移除参数，投递 `record_tool_result`（索引条目 +
///   写入失效展开）；取不到参数时传空串（安全降级）。
///
/// 剪裁关闭时返回 `None`：不订阅、零开销。
pub fn spawn_pruning_recorder(
    bus: &EventBus,
    assembly: Arc<ContextTrimmerAssembly>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !assembly.is_pruning() {
        return None;
    }
    let mut rx = bus.subscribe();
    Some(tokio::spawn(async move {
        // (session_id, call_id) → 工具参数 JSON；call_id 跨 agent 可能重复，
        // 带上 session_id 避免碰撞。结果消费后移除，避免长期累积。
        let mut args_by_call: HashMap<(String, String), String> = HashMap::new();
        loop {
            match rx.recv().await {
                Ok(envelope) => {
                    let BusEvent::Frame(frame) = envelope.event else {
                        continue;
                    };
                    match frame.event {
                        AgentEvent::ToolCallRequest {
                            call_id, arguments, ..
                        } => {
                            args_by_call.insert((frame.session_id, call_id), arguments);
                        }
                        AgentEvent::ToolCallResult {
                            call_id,
                            tool_name,
                            content,
                            is_error,
                            message_id,
                            ..
                        } => {
                            let arguments = args_by_call
                                .remove(&(frame.session_id.clone(), call_id))
                                .unwrap_or_default();
                            assembly.record_tool_result(
                                &frame.session_id,
                                message_id,
                                &tool_name,
                                &arguments,
                                &content,
                                is_error,
                            );
                        }
                        _ => {}
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "剪裁索引记录器滞后，已丢弃最旧帧");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }))
}

/// outbound 任务：把总线显示域帧转发给连接；订阅者滞后（`Lagged`）时对连接
/// 当前的**目标 session** 做一次 join 式增量 replay（去重 + 节流）。`Closed`
/// 仍 `break`；replay 失败仅日志，绝不影响主转发流程。
fn spawn_outbound(
    mut bus_rx: tokio::sync::broadcast::Receiver<BusEnvelope>,
    response_tx: mpsc::Sender<Result<proto::ServerMessage, Status>>,
    pending_queries: Arc<Mutex<HashMap<String, PendingQuery>>>,
    session_mgr: Arc<SessionManager>,
    replay_state: Arc<Mutex<ReplayState>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let envelope = match bus_rx.recv().await {
                Ok(envelope) => envelope,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "chat 订阅者滞后，已丢弃最旧帧");
                    replay_target_session(&response_tx, &session_mgr, &replay_state).await;
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            // 出站仅转发显示域帧；hook 域事件不面向 TUI，仅供 hook 执行器消费。
            let frame = match envelope.event {
                BusEvent::Frame(frame) => frame,
                BusEvent::Hook(_) => continue,
            };
            let sid = frame.session_id.clone();
            match frame.event {
                AgentEvent::UserQuery {
                    query_id,
                    message,
                    options,
                    allow_other,
                    kind,
                    respond,
                } => {
                    // Store the respond sender so the inbound task can route
                    // UserResponse back directly to the waiting agent loop.
                    pending_queries.lock().unwrap().insert(
                        query_id.clone(),
                        PendingQuery {
                            respond,
                            session_id: sid.clone(),
                            message: message.clone(),
                            options: options.clone(),
                            allow_other,
                            kind,
                        },
                    );
                    let proto_msg = proto::ServerMessage {
                        payload: Some(proto::server_message::Payload::UserQuery(
                            proto::UserQuery {
                                query_id,
                                message,
                                options,
                                allow_other,
                                session_id: sid,
                                kind: proto_user_query_kind(kind),
                            },
                        )),
                    };
                    if response_tx.send(Ok(proto_msg)).await.is_err() {
                        break;
                    }
                }
                _ => {
                    if let Some(proto_msg) =
                        agent_event_to_server_message(frame.event, &sid, &frame.agent_name)
                        && let Some(payload) = proto_msg.payload
                        && response_tx
                            .send(Ok(proto::ServerMessage {
                                payload: Some(payload),
                            }))
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
            }
        }
    })
}

/// 对连接当前目标 session 做一次 join 式**增量** replay。
///
/// 仅当存在目标 session 且已过节流窗口时执行；从 `replay_from` 水位起回放，
/// 避免与已收帧重复。任何失败仅记日志，不影响主转发流程。
async fn replay_target_session(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session_mgr: &SessionManager,
    replay_state: &Arc<Mutex<ReplayState>>,
) {
    let (session_id, from, allowed) = {
        let state = replay_state.lock().unwrap();
        let Some(target) = state.target.clone() else {
            return;
        };
        let from = state.replay_from(&target);
        (target, from, state.throttle_allows(Instant::now()))
    };
    if !allowed {
        return;
    }
    let session = match session_mgr.get(&session_id) {
        Ok(session) => session,
        Err(e) => {
            tracing::warn!(session_id = %session_id, error = %e, "lagged replay: 加载 session 失败，跳过");
            return;
        }
    };
    // 先记录（回放中标记 + 节流），确保回放进行中再次 Lagged 不叠加。
    let upto = session.history.len();
    replay_state
        .lock()
        .unwrap()
        .note_replayed(&session_id, upto, Instant::now());
    let bindings = child_session_bindings(session_mgr, &session_id);
    let approvals = approvals_by_call_id(session_mgr, &session_id);
    if replay_session_history_from(response_tx, &session, from, &bindings, &approvals)
        .await
        .is_err()
    {
        tracing::warn!(session_id = %session_id, "lagged replay: 发送中断，忽略");
    }
}

fn session_to_proto(
    session: &visp_core::session::Session,
    available_models: &[String],
    model_keys: &[String],
    model_configs: &[LlmModelConfig],
) -> proto::Session {
    let status = match session.status {
        SessionStatus::Idle => proto::SessionStatus::Idle,
        SessionStatus::Running => proto::SessionStatus::Running,
        SessionStatus::Completed => proto::SessionStatus::Completed,
        SessionStatus::Error => proto::SessionStatus::Error,
    };

    let elapsed = session.created_at.elapsed();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let created_secs = now.as_secs() as i64 - elapsed.as_secs() as i64;

    // proto model_key 字段用于 CLI 状态栏显示，用 key 格式 "{provider}/{name}"
    let display_model_key = session
        .config
        .model_key
        .clone()
        .or_else(|| {
            model_configs
                .iter()
                .find(|mc| mc.model == session.config.model)
                .map(|mc| mc.key())
        })
        .unwrap_or_else(|| session.config.model.clone());

    // proto model 字段用于 CLI 状态栏显示，使用 key 格式 "{provider}/{name}"
    // 以便 CLI 端 split_model_name 能正确拆出 provider 和模型名
    let display_model = display_model_key.clone();

    proto::Session {
        session_id: session.id.clone(),
        status: status.into(),
        project_path: session.project_path.to_string_lossy().to_string(),
        model: display_model,
        last_user_message: session.last_user_message.clone().unwrap_or_default(),
        created_at: Some(prost_types::Timestamp {
            seconds: created_secs,
            nanos: 0,
        }),
        available_models: available_models.to_vec(),
        model_keys: model_keys.to_vec(),
        model_key: display_model_key,
    }
}

/// 忙拒绝错误码（设计 §5.6）：会话存在在途循环时拒绝新用户输入。
const SESSION_BUSY_CODE: &str = "SessionBusy";
/// 忙拒绝文案。**不得**含 `cancelled`（大小写不敏感），否则 ACP 会误判为用户取消。
const SESSION_BUSY_MESSAGE: &str = "正在生成，请稍候";
/// 非主会话 / 未知会话拒绝码（语义保持现状）。
const SESSION_NOT_ACTIVE_CODE: &str = "SessionNotActive";

/// 用户输入受理决策三态（无副作用纯函数出参）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserInputDecision {
    /// 受理：主会话且无在途循环。
    Accept,
    /// 拒绝：非主会话 / 未知会话。
    RejectNotActive,
    /// 拒绝：主会话存在在途循环。
    RejectBusy,
}

/// 判定用户输入是否受理（纯函数，无副作用）。
///
/// - 入参：`is_main`（是否主会话）、`has_inflight_loop`（是否存在在途循环令牌）。
/// - 判据只用 `has_inflight_loop`，**不读取、不修改**会话 `status`。
/// - 真实分支与测试共用本函数，避免「测试内复制判定逻辑」的假覆盖。
fn decide_user_input(is_main: bool, has_inflight_loop: bool) -> UserInputDecision {
    if !is_main {
        UserInputDecision::RejectNotActive
    } else if has_inflight_loop {
        UserInputDecision::RejectBusy
    } else {
        UserInputDecision::Accept
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn session_error_msg(code: &str, message: &str, session_id: &str) -> proto::ServerMessage {
    proto::ServerMessage {
        payload: Some(proto::server_message::Payload::Error(proto::Error {
            code: code.to_owned(),
            message: message.to_owned(),
            session_id: session_id.to_owned(),
            agent_name: String::new(),
        })),
    }
}

/// 手动 `/compact` 的摘要回显出口：直接写发起连接的 Chat 流。
///
/// system 段与 assistant 增量走 `TextDelta`（system 首行带标题），user 段走
/// `UserMessage`（TUI 渲染为 User 行）。发送失败只返回错误字符串，由压缩层
/// 记 debug 日志，不阻断压缩。
struct CompactChannelEcho<'a> {
    response_tx: &'a mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session_id: &'a str,
    transcript: Mutex<EchoTranscript>,
}

impl CompactChannelEcho<'_> {
    async fn send_text_delta(&self, delta: String) -> Result<(), String> {
        let frame = proto::ServerMessage {
            payload: Some(proto::server_message::Payload::TextDelta(
                proto::TextDelta {
                    delta,
                    session_id: self.session_id.to_owned(),
                    agent_name: String::new(),
                },
            )),
        };
        self.response_tx
            .send(Ok(frame))
            .await
            .map_err(|error| error.to_string())
    }

    async fn send_user_message(&self, content: String) -> Result<(), String> {
        let frame = proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UserMessage(
                proto::UserMessage {
                    content,
                    session_id: self.session_id.to_owned(),
                },
            )),
        };
        self.response_tx
            .send(Ok(frame))
            .await
            .map_err(|error| error.to_string())
    }
}

#[async_trait::async_trait]
impl CompactionEcho for CompactChannelEcho<'_> {
    async fn system(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().system = text.to_string();
        self.send_text_delta(format!("{SUMMARY_SYSTEM_ECHO_TITLE}\n{text}"))
            .await
    }

    async fn user(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().user = text.to_string();
        self.send_user_message(text.to_string()).await
    }

    async fn assistant_delta(&self, text: &str) -> Result<(), String> {
        self.transcript.lock().unwrap().assistant.push_str(text);
        self.send_text_delta(text.to_string()).await
    }

    async fn finish_assistant(&self) -> Result<(), String> {
        // 空 UserMessage 只作显示边界：TUI 先 flush 当前 assistant 块，
        // 空内容不会产生任何 ChatLine；不进 DB、不回放。
        self.send_user_message(String::new()).await
    }

    fn transcript(&self) -> EchoTranscript {
        self.transcript.lock().unwrap().clone()
    }
}

/// 手动压缩成功后把三段回显内容落库（`skip_context = true`，仅供回放）。
fn persist_manual_echo(session_mgr: &SessionManager, session_id: &str, transcript: EchoTranscript) {
    let mut system = Message::system(transcript.system);
    system.skip_context = true;
    let mut user = Message::user(transcript.user);
    user.skip_context = true;
    let mut assistant = Message::assistant(transcript.assistant);
    assistant.skip_context = true;

    for mut message in [system, user, assistant] {
        message.estimated_tokens = estimate_message_tokens(&message);
        if let Err(error) = session_mgr.append_message(session_id, message) {
            // 落库失败只告警：回显是旁路能力，不影响压缩结果。
            tracing::warn!(
                session_id,
                %error,
                "failed to persist manual compaction echo message"
            );
            return;
        }
    }
}

/// 手动 `/compact` 执行入口（inbound 任务内调用）。
///
/// 前置条件由调用方保证：会话已受理（主会话、无在途循环）。本函数：
/// 1. 压缩开关关闭 → 错误帧；
/// 2. 会话级 `compacting` 互斥被占用 → `SessionBusy`（不重复计费）；
/// 3. 复用自动压缩执行器，但强制压缩（`force = true`）：不因「当前占用
///    低于目标」而跳过，尽量折叠到仅保留 `keep_recent_turns` 个回合；
/// 4. 终态帧 `Done` + 一行 transient `StatusUpdate`（不落 DB、不进 history）。
async fn handle_compact_command(
    session_mgr: &Arc<SessionManager>,
    provider: &Arc<StdRwLock<Arc<dyn LlmProvider>>>,
    providers: &HashMap<String, Arc<dyn LlmProvider>>,
    compaction_guard: &Arc<CompactionGuard>,
    daemon_config: &Arc<DaemonConfig>,
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session_id: &str,
) {
    let policy = policy_from_section(&daemon_config.compaction);
    if !policy.enabled {
        let _ = response_tx
            .send(Ok(session_error_msg(
                "CompactionDisabled",
                "Compaction is disabled",
                session_id,
            )))
            .await;
        return;
    }

    // 兜底：即便上游守卫漏网，在途循环期间也绝不并发压缩。
    if session_mgr.has_inflight_loop(session_id) {
        let _ = response_tx
            .send(Ok(session_error_msg(
                SESSION_BUSY_CODE,
                SESSION_BUSY_MESSAGE,
                session_id,
            )))
            .await;
        return;
    }

    // 会话级 compacting 互斥：执行期内第二个 `/compact` 直接忙拒绝。
    let Some(_compaction_lock) = compaction_guard.try_lock(session_id) else {
        let _ = response_tx
            .send(Ok(session_error_msg(
                SESSION_BUSY_CODE,
                SESSION_BUSY_MESSAGE,
                session_id,
            )))
            .await;
        return;
    };

    let session = match session_mgr.get(session_id) {
        Ok(session) => session,
        Err(error) => {
            let _ = response_tx
                .send(Ok(session_error_msg(
                    SESSION_NOT_ACTIVE_CODE,
                    &format!(
                        "Session {} is not active",
                        &session_id[..session_id.len().min(8)]
                    ),
                    session_id,
                )))
                .await;
            tracing::warn!(session_id, %error, "compact command: session lookup failed");
            return;
        }
    };

    // 手动压缩与自动路径同源：模板相对会话项目根解析（P1-18）。
    let (template, warnings) = visp_config::load_summary_template(
        &session.project_path,
        daemon_config.compaction.summary_template_path.as_deref(),
    );
    for warning in warnings {
        tracing::warn!(session_id, %warning, "compaction summary template fallback");
    }

    let prev_up_to = CheckpointStore::latest_checkpoint(session_mgr.as_ref(), session_id)
        .ok()
        .flatten()
        .map(|checkpoint| checkpoint.up_to_index)
        .unwrap_or(0);

    // 会话自己的 model 可能对应另一个 endpoint：按会话配置解析 model key，
    // 命中 providers 时用对应 provider，否则退回全局 current provider。
    let key = visp_config::resolve_model_key(None, &session.config, daemon_config);
    let provider = providers.get(&key).cloned().unwrap_or_else(|| {
        tracing::warn!(
            model_key = %key,
            "compact: no provider for resolved model key, falling back to current provider"
        );
        provider.read().unwrap().clone()
    });
    // 手动压缩与自动路径同源：按 `(provider, model, cwd)` 读 `prompt_snapshot.tokens`
    // 作为 system prompt 真值；非 sqlite 驱动或查询失败时回退 0（目标偏大，
    // 不会因「压完仍越线」引发重复压缩）。
    let system_tokens = if daemon_config.storage.driver == "sqlite" {
        match SqliteSessionStore::open(&daemon_config.storage.path) {
            Ok(store) => visp_daemon::prompt_snapshot::snapshot_estimated_tokens(
                &store,
                &session.config,
                &session.project_path,
            )
            .unwrap_or(0),
            Err(error) => {
                tracing::warn!(
                    %error,
                    session_id,
                    "compact: open store for system token snapshot failed"
                );
                0
            }
        }
    } else {
        0
    };

    let cancel = CancellationToken::new();
    let job = CompactionJob {
        session_id,
        history: &session.history,
        session_config: &session.config,
        system_tokens,
        policy: &policy,
        template: &template,
        language: SUMMARY_LANGUAGE,
        cancel: &cancel,
        force: true,
    };

    let echo = CompactChannelEcho {
        response_tx,
        session_id,
        transcript: Mutex::new(EchoTranscript::default()),
    };
    // 摘要调用可能耗时数十秒：先给一行进度提示（transient，不落库）。
    send_compact_status(response_tx, session_id, "正在压缩上下文…".to_string()).await;
    let result = run_compaction_with_echo(
        job,
        provider.as_ref(),
        session_mgr.as_ref() as &dyn CheckpointStore,
        Some(&echo),
    )
    .await;
    match result {
        Ok(Some(checkpoint)) => {
            let covered = checkpoint.up_to_index.saturating_sub(prev_up_to);
            persist_manual_echo(session_mgr.as_ref(), session_id, echo.transcript());
            send_compact_status(response_tx, session_id, format!("已压缩 {covered} 条消息")).await;
            send_compact_done(response_tx, session_id).await;
            tracing::info!(
                session_id,
                covered,
                up_to_index = checkpoint.up_to_index,
                "manual compaction completed"
            );
        }
        Ok(None) => {
            // force 模式下唯一可能：历史太短，保留回合下限之外没有可折叠内容。
            send_compact_status(response_tx, session_id, "没有可压缩的历史".to_string()).await;
            send_compact_done(response_tx, session_id).await;
        }
        Err(error) => {
            tracing::warn!(session_id, %error, "manual compaction failed");
            // 终态：错误帧本身即可复位前端 generating（与 /init* 一致）。
            let _ = response_tx
                .send(Ok(session_error_msg(
                    "CompactionFailed",
                    &error.to_string(),
                    session_id,
                )))
                .await;
        }
    }
}

/// 发送一行 transient 状态（前端按 `StatusUpdate.message` 显示，不入 history）。
async fn send_compact_status(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session_id: &str,
    message: String,
) {
    let frame = proto::ServerMessage {
        payload: Some(proto::server_message::Payload::StatusUpdate(
            proto::StatusUpdate {
                session_id: session_id.to_owned(),
                message,
                agent_name: String::new(),
                user_inputs: vec![],
                view_only: false,
            },
        )),
    };
    let _ = response_tx.send(Ok(frame)).await;
}

/// 发送终态帧 `Done`（复位前端 `generating` 门禁）。
async fn send_compact_done(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session_id: &str,
) {
    let frame = proto::ServerMessage {
        payload: Some(proto::server_message::Payload::Done(proto::Done {
            session_id: session_id.to_owned(),
        })),
    };
    let _ = response_tx.send(Ok(frame)).await;
}

/// BFS 收集 root_id 的所有后代 session（不含 root）。
/// - 软上限 50（BFS 层级优先，超限保留较早创建的）
/// - visited 集合防环
/// - 单 session 加载失败用 tracing::warn! 记录并跳过
const DESCENDANT_SOFT_LIMIT: usize = 50;

fn collect_descendants(
    session_mgr: &SessionManager,
    root_id: &str,
) -> Vec<visp_core::session::Session> {
    let mut result: Vec<visp_core::session::Session> = Vec::new();
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();

    visited.insert(root_id.to_string());
    queue.push_back(root_id.to_string());

    while let Some(parent_id) = queue.pop_front() {
        if result.len() >= DESCENDANT_SOFT_LIMIT {
            break;
        }
        let children = match session_mgr.list_child_sessions(&parent_id) {
            Ok(children) => children,
            Err(e) => {
                tracing::warn!(parent_id, error = %e, "collect_descendants: list_child_sessions failed, skipping");
                continue;
            }
        };
        let mut children = children;
        // 按 created_at 升序
        children.sort_by_key(|a| a.created_at);

        for child in children {
            if result.len() >= DESCENDANT_SOFT_LIMIT {
                break;
            }
            if visited.insert(child.id.clone()) {
                result.push(child.clone());
                queue.push_back(child.id);
            }
        }
    }

    result
}

/// 构建「父 tool_call_id → 子 session id」映射（用于历史回放还原 AgentCall）。
///
/// 只查直接子 session；重放某个 session 历史时只关心它自己 spawn 出的子 agent。
/// 查询失败退化为空映射（历史照常回放，agent 块降级为普通 ToolCall）。
fn child_session_bindings(
    session_mgr: &SessionManager,
    parent_session_id: &str,
) -> HashMap<String, String> {
    session_mgr
        .list_child_sessions(parent_session_id)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.parent_tool_call_id.map(|call_id| (call_id, s.id)))
        .collect()
}

/// 读取某 session 的审批决策并按 `tool_call_id` 建索引（用于回放时关联 ToolResult）。
///
/// 没有 `tool_call_id` 的记录无法关联到具体工具帧，直接弃用（回放时不展示）；
/// 同一 `tool_call_id` 出现多条时后者覆盖前者（正常路径每个调用只记录一次）。
fn approvals_by_call_id(
    session_mgr: &SessionManager,
    session_id: &str,
) -> HashMap<String, ApprovalRecord> {
    let mut map = HashMap::new();
    for rec in session_mgr.list_approvals(session_id) {
        if let Some(call_id) = rec.tool_call_id.clone() {
            map.insert(call_id, rec);
        }
    }
    map
}

/// 构造一条回放用的审批决策 notice。
fn approval_decision_notice(rec: &ApprovalRecord, session_id: &str) -> proto::ServerMessage {
    proto::ServerMessage {
        payload: Some(proto::server_message::Payload::ApprovalDecision(
            proto::ApprovalDecisionNotice {
                tool_name: rec.tool_name.clone(),
                tool_call_id: rec.tool_call_id.clone().unwrap_or_default(),
                decision: rec.decision.as_str().to_string(),
                detail: rec.detail.clone().unwrap_or_default(),
                session_id: session_id.to_string(),
            },
        )),
    }
}

/// 构造一条回放用的 UserQuery notice（只读展示，不弹交互框）。
fn user_query_notice(msg: &Message, session_id: &str) -> Option<proto::ServerMessage> {
    let info = msg.user_query.as_ref()?;
    Some(proto::ServerMessage {
        payload: Some(proto::server_message::Payload::UserQueryNotice(
            proto::UserQueryNotice {
                message: info.message.clone(),
                options: info.options.clone(),
                allow_other: info.allow_other,
                kind: proto_user_query_kind(info.kind),
                session_id: session_id.to_string(),
            },
        )),
    })
}

/// 回放单个 session 的历史（无子 session 绑定映射，agent 块降级为 ToolCall）。
#[cfg(test)]
async fn replay_session_history(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session: &visp_core::session::Session,
) -> Result<(), ()> {
    replay_session_history_with_bindings(response_tx, session, &HashMap::new(), &HashMap::new())
        .await
}

/// 回放单个 session 的历史作为只读帧，并携带子 session 绑定映射与审批决策。
/// 发送：StatusUpdate(view_only=true) → 消息帧（含 notice）→ Done
async fn replay_session_history_with_bindings(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session: &visp_core::session::Session,
    bindings: &HashMap<String, String>,
    approvals: &HashMap<String, ApprovalRecord>,
) -> Result<(), ()> {
    replay_session_history_from(response_tx, session, 0, bindings, approvals).await
}

/// 从 `from` 下标起回放 session 历史的尾部（增量回放，避免重复已收帧）。
/// 始终先发 StatusUpdate(view_only=true)，末尾发 Done；`from` 之前的消息跳过。
///
/// `approvals` 以 `tool_call_id` 为键：回放 ToolResult 前先发对应的
/// `ApprovalDecisionNotice`；没有对应 ToolResult 的决策在末尾补发（见函数尾部）。
async fn replay_session_history_from(
    response_tx: &mpsc::Sender<Result<proto::ServerMessage, Status>>,
    session: &visp_core::session::Session,
    from: usize,
    bindings: &HashMap<String, String>,
    approvals: &HashMap<String, ApprovalRecord>,
) -> Result<(), ()> {
    let session_id = session.id.clone();
    let agent_name = session.agent_name.clone();

    // 收集所有 Role::User 消息作为 user_inputs（排除 skip_context 与空白内容）
    let user_inputs: Vec<String> = session
        .history
        .iter()
        .filter(|m| m.role == Role::User && !m.skip_context && !m.content.trim().is_empty())
        .map(|m| m.content.clone())
        .collect();

    // StatusUpdate with view_only=true
    {
        let msg = proto::ServerMessage {
            payload: Some(proto::server_message::Payload::StatusUpdate(
                proto::StatusUpdate {
                    session_id: session_id.clone(),
                    message: format!("Viewing session {}", &session_id[..session_id.len().min(8)]),
                    user_inputs,
                    agent_name: agent_name.clone(),
                    view_only: true,
                },
            )),
        };
        if response_tx.send(Ok(msg)).await.is_err() {
            return Err(());
        }
    }

    // 本回放窗口内出现过的 tool_call_id（用于判断末尾补发的审批是否属于窗口）。
    let window_call_ids: std::collections::HashSet<String> = session
        .history
        .iter()
        .skip(from)
        .flat_map(|m| {
            let mut ids: Vec<String> = Vec::new();
            if let Some(id) = &m.tool_call_id {
                ids.push(id.clone());
            }
            if let Some(tcs) = &m.tool_calls {
                ids.extend(tcs.iter().map(|tc| tc.id.clone()));
            }
            ids
        })
        .collect();

    // 已随 ToolResult 发出的审批，避免末尾重复补发。
    let mut matched_approvals: std::collections::HashSet<String> = std::collections::HashSet::new();

    // 回放历史：Assistant→TextDelta(+UserQueryNotice+ToolCall)，Tool→ToolResult，User→跳过
    for msg in session.history.iter().skip(from) {
        match msg.role {
            Role::Assistant => {
                // 文本
                if !msg.content.is_empty() {
                    let td_msg = proto::ServerMessage {
                        payload: Some(proto::server_message::Payload::TextDelta(
                            proto::TextDelta {
                                delta: msg.content.clone(),
                                session_id: session_id.clone(),
                                agent_name: agent_name.clone(),
                            },
                        )),
                    };
                    if response_tx.send(Ok(td_msg)).await.is_err() {
                        return Err(());
                    }
                }
                // UserQuery 回放：紧跟普通文本之后，只读展示，不弹交互框。
                if let Some(notice) = user_query_notice(msg, &session_id)
                    && response_tx.send(Ok(notice)).await.is_err()
                {
                    return Err(());
                }
                // Send UsageInfo if token data available
                // （置于 ToolCall 帧之前：与实时路径顺序一致，TUI 在 ToolCall
                // 帧 flush 中间块时消费该帧，为块追加统计行）
                if let Some(input_tokens) = msg.actual_tokens_input {
                    let ui_msg = proto::ServerMessage {
                        payload: Some(proto::server_message::Payload::UsageInfo(
                            proto::UsageInfo {
                                cost: 0.0,
                                input_tokens,
                                output_tokens: msg.actual_tokens_output.unwrap_or(0),
                                tool_calls: msg.tool_call_count.unwrap_or(0),
                                cache_creation_input_tokens: msg.actual_cache_write.unwrap_or(0),
                                cache_read_input_tokens: msg.actual_cache_read.unwrap_or(0),
                                session_id: session_id.clone(),
                            },
                        )),
                    };
                    if response_tx.send(Ok(ui_msg)).await.is_err() {
                        return Err(());
                    }
                }
                // Tool calls
                if let Some(tool_calls) = &msg.tool_calls {
                    for tc in tool_calls {
                        let tc_msg = proto::ServerMessage {
                            payload: Some(proto::server_message::Payload::ToolCall(
                                proto::ToolCall {
                                    call_id: tc.id.clone(),
                                    tool_name: tc.name.clone(),
                                    arguments: tc.arguments.clone(),
                                    session_id: session_id.clone(),
                                    agent_name: agent_name.clone(),
                                    sub_session_id: bindings
                                        .get(&tc.id)
                                        .cloned()
                                        .unwrap_or_default(),
                                },
                            )),
                        };
                        if response_tx.send(Ok(tc_msg)).await.is_err() {
                            return Err(());
                        }
                    }
                }
            }
            Role::Tool => {
                let call_id = msg.tool_call_id.clone().unwrap_or_default();
                // 先发审批 notice，再发 ToolResult，保证展示上“决策 → 结果”的顺序。
                if !call_id.is_empty()
                    && let Some(rec) = approvals.get(&call_id)
                {
                    matched_approvals.insert(call_id.clone());
                    if response_tx
                        .send(Ok(approval_decision_notice(rec, &session_id)))
                        .await
                        .is_err()
                    {
                        return Err(());
                    }
                }
                let tr_msg = proto::ServerMessage {
                    payload: Some(proto::server_message::Payload::ToolResult(
                        proto::ToolResult {
                            call_id,
                            tool_name: String::new(),
                            content: msg.content.clone(),
                            is_error: msg
                                .tool_result_is_error
                                .unwrap_or(msg.kind == visp_core::message::MessageType::Error),
                            session_id: session_id.clone(),
                            agent_name: agent_name.clone(),
                        },
                    )),
                };
                if response_tx.send(Ok(tr_msg)).await.is_err() {
                    return Err(());
                }
            }
            Role::User => {
                let um_msg = proto::ServerMessage {
                    payload: Some(proto::server_message::Payload::UserMessage(
                        proto::UserMessage {
                            content: msg.content.clone(),
                            session_id: session_id.clone(),
                        },
                    )),
                };
                if response_tx.send(Ok(um_msg)).await.is_err() {
                    return Err(());
                }
            }
            _ => {}
        }
    }

    // 补发没有匹配到 ToolResult 的审批决策（如 tool 执行被取消、结果未落库）。
    // 全量回放（from == 0）补发全部未匹配项；增量回放只补发属于本窗口的，
    // 避免把已回放过的旧 notice 再发一遍。按 (created_at, tool_call_id) 排序保证确定性。
    let mut leftovers: Vec<&ApprovalRecord> = approvals
        .iter()
        .filter(|(call_id, _)| !matched_approvals.contains(*call_id))
        .filter(|(call_id, _)| from == 0 || window_call_ids.contains(*call_id))
        .map(|(_, rec)| rec)
        .collect();
    leftovers.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.tool_call_id.cmp(&b.tool_call_id))
    });
    for rec in leftovers {
        if response_tx
            .send(Ok(approval_decision_notice(rec, &session_id)))
            .await
            .is_err()
        {
            return Err(());
        }
    }

    // Done
    let done_msg = proto::ServerMessage {
        payload: Some(proto::server_message::Payload::Done(proto::Done {
            session_id: session_id.clone(),
        })),
    };
    let _ = response_tx.send(Ok(done_msg)).await;
    Ok(())
}

/// core 侧 [`PermissionKind`] → proto `UserQueryKind`（P1-12）。
///
/// `Approval` 映射到枚举 0，因此缺少 `kind` 字段的旧帧/旧数据仍按审批语义解释。
fn proto_user_query_kind(kind: PermissionKind) -> i32 {
    match kind {
        PermissionKind::Approval => proto::UserQueryKind::Approval as i32,
        PermissionKind::Question => proto::UserQueryKind::Question as i32,
    }
}

fn agent_event_to_server_message(
    event: AgentEvent,
    session_id: &str,
    agent_name: &str,
) -> Option<proto::ServerMessage> {
    let sid = session_id.to_owned();
    let aname = agent_name.to_owned();
    match event {
        AgentEvent::TextDelta(delta) => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::TextDelta(
                proto::TextDelta {
                    delta,
                    session_id: sid,
                    agent_name: aname,
                },
            )),
        }),
        // 压缩回显的 user 段：TUI 渲染为 User 行（与历史回放同一帧类型）。
        AgentEvent::UserMessage(content) => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UserMessage(
                proto::UserMessage {
                    content,
                    session_id: sid,
                },
            )),
        }),
        AgentEvent::ToolCallRequest {
            call_id,
            tool_name,
            arguments,
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::ToolCall(proto::ToolCall {
                call_id,
                tool_name,
                arguments,
                session_id: sid,
                agent_name: aname,
                // 实时帧不携带子 session 绑定：由 orchestrator 的 SessionStart
                // 帧驱动 TUI 升级为 AgentCall（重放路径才填此字段）。
                sub_session_id: String::new(),
            })),
        }),
        AgentEvent::ToolCallResult {
            call_id,
            tool_name,
            content,
            is_error,
            ..
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::ToolResult(
                proto::ToolResult {
                    call_id,
                    content,
                    is_error,
                    tool_name,
                    session_id: sid,
                    agent_name: aname,
                },
            )),
        }),
        // PreToolUse 是 hook 事实，无对应的显示 ServerMessage。
        AgentEvent::PreToolUse { .. } => None,
        AgentEvent::UsageInfo {
            input_tokens,
            output_tokens,
            tool_calls,
            cache_creation_input_tokens,
            cache_read_input_tokens,
            cost,
            ..
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UsageInfo(
                proto::UsageInfo {
                    input_tokens,
                    output_tokens,
                    tool_calls,
                    cache_creation_input_tokens,
                    cache_read_input_tokens,
                    cost: cost.unwrap_or(0.0),
                    session_id: sid,
                },
            )),
        }),
        AgentEvent::UsageDelta {
            input_tokens,
            output_tokens,
            cache_creation_input_tokens,
            cache_read_input_tokens,
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UsageDelta(
                proto::UsageDelta {
                    input_tokens,
                    output_tokens,
                    cache_creation_input_tokens,
                    cache_read_input_tokens,
                    session_id: sid,
                },
            )),
        }),
        AgentEvent::ThinkingBlock(block) => {
            let thinking = block.get("thinking").and_then(|v| v.as_str()).unwrap_or("");
            let signature = block
                .get("signature")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            Some(proto::ServerMessage {
                payload: Some(proto::server_message::Payload::ThinkingBlock(
                    proto::ThinkingBlock {
                        thinking: thinking.to_string(),
                        signature: signature.to_string(),
                        session_id: sid,
                    },
                )),
            })
        }
        // 思考增量：proto 语义下的思考块帧，thinking=增量文本、signature 为空。
        // 消费方按「同 messageId 追加」消费，从而 O(n)。
        AgentEvent::ThinkingDelta(delta) => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::ThinkingBlock(
                proto::ThinkingBlock {
                    thinking: delta,
                    signature: String::new(),
                    session_id: sid,
                },
            )),
        }),
        AgentEvent::StatusUpdate(message) => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::StatusUpdate(
                proto::StatusUpdate {
                    message,
                    session_id: sid,
                    user_inputs: vec![],
                    agent_name: aname,
                    view_only: false,
                },
            )),
        }),
        AgentEvent::UserQuery {
            query_id,
            message,
            options,
            allow_other,
            kind,
            ..
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::UserQuery(
                proto::UserQuery {
                    query_id: query_id.clone(),
                    message: message.clone(),
                    options: options.clone(),
                    allow_other,
                    session_id: sid,
                    kind: proto_user_query_kind(kind),
                },
            )),
        }),
        AgentEvent::Error { code, message } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::Error(proto::Error {
                code: code.to_string(),
                message,
                session_id: sid,
                agent_name: aname,
            })),
        }),
        AgentEvent::ImageBlock {
            path,
            mime_type,
            remote_url,
        } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::ImageBlock(
                proto::ImageBlock {
                    path,
                    mime_type,
                    remote_url: remote_url.unwrap_or_default(),
                    session_id: sid,
                    agent_name: aname,
                },
            )),
        }),
        AgentEvent::ImageError { reason } => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::ImageError(
                proto::ImageError {
                    reason,
                    session_id: sid,
                    agent_name: aname,
                },
            )),
        }),
        AgentEvent::Done => Some(proto::ServerMessage {
            payload: Some(proto::server_message::Payload::Done(proto::Done {
                session_id: sid,
            })),
        }),
    }
}

// ── 步骤 4a：reload 结果到 proto 的单向映射 ─────────────────────────────

/// 核心逐项结果 → proto 条目（步骤 4a 的单向映射）。
///
/// `ReloadItem.changes` 是核心内部聚合的变更条目数；proto 的计数位按类别细分
/// （新增/修改/删除/跳过），核心未暴露该细分，故统一写入 `modified`，其余计数
/// 位保留 0。消息文本已包含统计摘要，细分为后续按需扩展点。
fn reload_item_to_proto(item: &ReloadItem) -> proto::reload_config_response::Item {
    proto::reload_config_response::Item {
        category: reload_domain_category(item.domain).to_string(),
        success: item.success,
        message: item.message.clone(),
        added: 0,
        modified: item.changes as u32,
        deleted: 0,
        skipped: 0,
    }
}

/// 领域 → proto 类别字符串（`rules` / `skills` / `agents` / `system_prompt`）。
fn reload_domain_category(domain: ReloadDomain) -> &'static str {
    match domain {
        ReloadDomain::Rules => "rules",
        ReloadDomain::Skills => "skills",
        ReloadDomain::Agents => "agents",
        ReloadDomain::SystemPrompt => "system_prompt",
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────
#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
