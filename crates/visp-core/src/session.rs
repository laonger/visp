use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::agent::AgentLoopContext;
use crate::agent::Envelope;
use crate::agent_definition::PermissionRule;
use crate::error::SessionError;
use crate::message::Message;
use crate::message::Role;
use crate::provider::LlmConfig;

pub use visp_config::path::home_dir;
pub use visp_config::prompt::load_system_prompt_template;
pub use visp_config::skills::load_skills;
pub use visp_config::skills::strip_frontmatter;

/// 会话状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStatus {
    Idle,
    Running,
    Completed,
    Error,
}

/// 会话
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub project_path: PathBuf,
    pub status: SessionStatus,
    pub created_at: Instant,
    /// Unix 毫秒时间戳，用于 DB 持久化（Option 以兼容运行时无法确定时间的场景）
    pub created_at_unix: Option<i64>,
    pub history: Vec<Message>,
    /// 最后一条用户消息内容（用于 /list 显示），截断到 80 字符
    pub last_user_message: Option<String>,
    pub config: LlmConfig,
    pub system_prompt_template: String,
    /// 已审批的工具名称集合（Always Allow）
    pub approved_tools: HashSet<String>,
    /// 当前使用的 Agent 名称
    pub agent_name: String,
    /// 父 Session ID（子 Session 用）
    pub parent_id: Option<String>,
    /// 父消息中触发本子 session 的 tool_call_id（无则 None）。
    /// 重放历史时据此把父 session 的 ToolCall 还原为 AgentCall。
    pub parent_tool_call_id: Option<String>,
    /// 运行时权限规则集
    pub permission: Vec<PermissionRule>,
}

/// 会话存储抽象 trait
pub trait SessionStore: Send {
    fn create(&mut self, session: Session) -> Result<(), SessionError>;
    fn get(&self, session_id: &str) -> Result<Session, SessionError>;
    fn list(&self) -> Result<Vec<Session>, SessionError>;
    fn delete(&mut self, session_id: &str) -> Result<(), SessionError>;
    fn update(&mut self, session: Session) -> Result<(), SessionError>;

    /// 获取会话的全部消息
    fn get_messages(&self, session_id: &str) -> Result<Vec<Message>, SessionError>;
    /// 轻量查询：仅获取会话的 system_prompt_template，避免全量加载消息
    fn get_system_prompt(&self, session_id: &str) -> Result<String, SessionError>;
    /// 追加一条消息到会话
    fn append_message(&mut self, session_id: &str, message: Message) -> Result<(), SessionError>;
    /// 按项目路径过滤会话列表
    fn list_by_project(&self, project_path: &str) -> Result<Vec<Session>, SessionError>;
    /// 获取指定父会话的所有子会话
    fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<Session>, SessionError>;

    /// 返回该 store 的 checkpoint 能力；不支持时返回 `None`（默认）。
    ///
    /// 恢复会话时用它读取 `latest_checkpoint`；内存/测试 store 不必实现，
    /// SQLite 等持久化 store 返回 `Some(self)`。
    fn checkpoint_store(&self) -> Option<&dyn crate::compaction::CheckpointStore> {
        None
    }

    /// 返回该 store 的审批决策审计能力；不支持时返回 `None`（默认）。
    fn approval_store(&self) -> Option<&dyn crate::approval::ApprovalDecisionStore> {
        None
    }
}

/// 内存会话存储
pub struct InMemorySessionStore {
    sessions: HashMap<String, Session>,
}

impl InMemorySessionStore {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
        }
    }
}

impl Default for InMemorySessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionStore for InMemorySessionStore {
    fn create(&mut self, session: Session) -> Result<(), SessionError> {
        if self.sessions.contains_key(&session.id) {
            return Err(SessionError::AlreadyExists(session.id));
        }
        self.sessions.insert(session.id.clone(), session);
        Ok(())
    }

    fn get(&self, session_id: &str) -> Result<Session, SessionError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))
    }

    fn list(&self) -> Result<Vec<Session>, SessionError> {
        let mut sessions: Vec<Session> = self.sessions.values().cloned().collect();
        for session in &mut sessions {
            session.last_user_message = session
                .history
                .iter()
                .rev()
                .find(|m| m.role == Role::User)
                .map(|m| {
                    if m.content.chars().count() > 80 {
                        format!("{}...", m.content.chars().take(80).collect::<String>())
                    } else {
                        m.content.clone()
                    }
                });
        }
        Ok(sessions)
    }

    fn delete(&mut self, session_id: &str) -> Result<(), SessionError> {
        self.sessions
            .remove(session_id)
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))?;
        Ok(())
    }

    fn update(&mut self, session: Session) -> Result<(), SessionError> {
        if !self.sessions.contains_key(&session.id) {
            return Err(SessionError::NotFound(session.id));
        }
        self.sessions.insert(session.id.clone(), session);
        Ok(())
    }

    fn get_messages(&self, session_id: &str) -> Result<Vec<Message>, SessionError> {
        self.sessions
            .get(session_id)
            .map(|s| s.history.clone())
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))
    }

    fn get_system_prompt(&self, session_id: &str) -> Result<String, SessionError> {
        self.sessions
            .get(session_id)
            .map(|s| s.system_prompt_template.clone())
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))
    }

    fn append_message(&mut self, session_id: &str, message: Message) -> Result<(), SessionError> {
        self.sessions
            .get_mut(session_id)
            .map(|s| s.history.push(message))
            .ok_or_else(|| SessionError::NotFound(session_id.to_string()))
    }

    fn list_by_project(&self, project_path: &str) -> Result<Vec<Session>, SessionError> {
        let target = PathBuf::from(project_path);
        let mut sessions: Vec<Session> = self
            .sessions
            .values()
            .filter(|s| s.project_path == target)
            .cloned()
            .collect();
        for session in &mut sessions {
            session.last_user_message = session
                .history
                .iter()
                .rev()
                .find(|m| m.role == Role::User)
                .map(|m| {
                    if m.content.chars().count() > 80 {
                        format!("{}...", m.content.chars().take(80).collect::<String>())
                    } else {
                        m.content.clone()
                    }
                });
        }
        Ok(sessions)
    }

    fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<Session>, SessionError> {
        Ok(self
            .sessions
            .values()
            .filter(|s| s.parent_id.as_deref() == Some(parent_id))
            .cloned()
            .collect())
    }
}

impl SessionStore for Box<dyn SessionStore> {
    fn create(&mut self, session: Session) -> Result<(), SessionError> {
        (**self).create(session)
    }
    fn get(&self, session_id: &str) -> Result<Session, SessionError> {
        (**self).get(session_id)
    }
    fn list(&self) -> Result<Vec<Session>, SessionError> {
        (**self).list()
    }
    fn delete(&mut self, session_id: &str) -> Result<(), SessionError> {
        (**self).delete(session_id)
    }
    fn update(&mut self, session: Session) -> Result<(), SessionError> {
        (**self).update(session)
    }
    fn get_messages(&self, session_id: &str) -> Result<Vec<Message>, SessionError> {
        (**self).get_messages(session_id)
    }
    fn get_system_prompt(&self, session_id: &str) -> Result<String, SessionError> {
        (**self).get_system_prompt(session_id)
    }
    fn append_message(&mut self, session_id: &str, message: Message) -> Result<(), SessionError> {
        (**self).append_message(session_id, message)
    }
    fn list_by_project(&self, project_path: &str) -> Result<Vec<Session>, SessionError> {
        (**self).list_by_project(project_path)
    }
    fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<Session>, SessionError> {
        (**self).list_child_sessions(parent_id)
    }
    fn checkpoint_store(&self) -> Option<&dyn crate::compaction::CheckpointStore> {
        (**self).checkpoint_store()
    }
    fn approval_store(&self) -> Option<&dyn crate::approval::ApprovalDecisionStore> {
        (**self).approval_store()
    }
}

/// 参数：创建子会话
pub struct SubSessionParams {
    pub parent_id: Option<String>,
    pub agent_name: String,
    pub permission: Vec<PermissionRule>,
    /// Some = 复用已有 session，None = 新 UUID
    pub session_id: Option<String>,
    pub project_path: PathBuf,
    pub config: LlmConfig,
    /// 从父会话继承的已审批工具集合（Always Allow），使子 agent 无需重复审批
    pub approved_tools: HashSet<String>,
    /// 父消息中的 tool_call_id（触发本次 spawn 的调用），用于重放时还原 AgentCall。
    pub parent_tool_call_id: Option<String>,
}

/// 会话管理器
pub struct SessionManager {
    store: Arc<Mutex<dyn SessionStore>>,
    running_tokens: Mutex<HashMap<String, CancellationToken>>,
}

impl SessionManager {
    pub fn new(store: impl SessionStore + 'static) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            running_tokens: Mutex::new(HashMap::new()),
        }
    }

    /// 创建会话，自动加载系统 prompt 模板
    pub fn create(&self, project_path: &Path, config: LlmConfig) -> Result<Session, SessionError> {
        let id = Uuid::new_v4().to_string();
        let prompt_template = load_system_prompt_template(project_path);

        let session = Session {
            id,
            project_path: project_path.to_path_buf(),
            status: SessionStatus::Idle,
            created_at: Instant::now(),
            created_at_unix: None,
            history: Vec::new(),
            last_user_message: None,
            config,
            system_prompt_template: prompt_template,
            approved_tools: HashSet::new(),
            agent_name: "default".to_string(),
            parent_id: None,
            parent_tool_call_id: None,
            permission: Vec::new(),
        };

        let mut store = self.store.lock().unwrap();
        let cloned = session.clone();
        store.create(cloned)?;

        Ok(session)
    }

    /// 创建子会话（多 Agent）
    /// session_id 为 Some 时复用已有 session，否则生成新 UUID
    pub fn create_sub(&self, params: SubSessionParams) -> Result<Session, SessionError> {
        // 复用
        if let Some(sid) = &params.session_id {
            let store = self.store.lock().unwrap();
            if let Ok(existing) = store.get(sid) {
                return Ok(existing);
            }
        }

        let id = params
            .session_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let base = load_system_prompt_template(&params.project_path);
        let system_prompt_template = format!(
            "You are agent \"{}\" working on a project.\n\n{base}",
            params.agent_name
        );

        let session = Session {
            id,
            project_path: params.project_path,
            status: SessionStatus::Idle,
            created_at: Instant::now(),
            created_at_unix: None,
            history: Vec::new(),
            last_user_message: None,
            config: params.config,
            system_prompt_template,
            approved_tools: params.approved_tools,
            agent_name: params.agent_name,
            parent_id: params.parent_id,
            parent_tool_call_id: params.parent_tool_call_id,
            permission: params.permission,
        };

        let mut store = self.store.lock().unwrap();
        let cloned = session.clone();
        store.create(cloned)?;
        Ok(session)
    }

    /// 删除会话，如有运行中的 agent 则先 cancel
    pub fn delete(&self, id: &str) -> Result<(), SessionError> {
        // Cancel running token if any
        if let Some(token) = self.running_tokens.lock().unwrap().remove(id) {
            token.cancel();
        }

        let mut store = self.store.lock().unwrap();
        store.delete(id)
    }

    /// 启动 agent 循环，检查状态必须为 Idle
    /// 启动 agent 循环。
    ///
    /// `global_tx` / `permission_rules` 用于多 Agent 模式；
    /// 单 Agent 模式（测试 / 旧路径）传 `None` 即可。
    ///
    /// bash 高危命令审批默认开启；需要按配置关闭时调用
    /// [`Self::start_loop_with_bash_confirm_mode`]。
    pub fn start_loop(
        &self,
        id: &str,
        context_trimmer: &Arc<dyn crate::context::ContextTrimmer + Send + Sync>,
        global_tx: Option<mpsc::Sender<Envelope>>,
        permission_rules: Option<Arc<Vec<PermissionRule>>>,
    ) -> Result<AgentLoopContext, SessionError> {
        self.start_loop_with_bash_confirm_mode(
            id,
            context_trimmer,
            global_tx,
            permission_rules,
            true,
            None,
        )
    }

    /// 启动 agent 循环，并显式指定 `bash_confirm_mode` 与回合内压缩执行器。
    ///
    /// `bash_confirm_mode=false` 时，agent loop 对 `bash` 工具跳过审批弹窗
    /// 直接执行；权限闸门（deny）与 bash 工具内部的 `is_blocked` 黑名单
    /// 仍然生效。
    ///
    /// `in_turn_compactor` 为 daemon 注入的回合内摘要执行器；`None` 时 core
    /// 侧整体跳过回合内折叠（行为与现状一致），回合起点压缩不受影响。
    pub fn start_loop_with_bash_confirm_mode(
        &self,
        id: &str,
        context_trimmer: &Arc<dyn crate::context::ContextTrimmer + Send + Sync>,
        global_tx: Option<mpsc::Sender<Envelope>>,
        permission_rules: Option<Arc<Vec<PermissionRule>>>,
        bash_confirm_mode: bool,
        in_turn_compactor: Option<Arc<dyn crate::compaction::InTurnCompactor + Send + Sync>>,
    ) -> Result<AgentLoopContext, SessionError> {
        let token = CancellationToken::new();

        let mut store = self.store.lock().unwrap();
        let session = store.get(id)?;

        if session.status != SessionStatus::Idle {
            return Err(SessionError::SessionBusy {
                session_id: id.to_string(),
            });
        }

        let mut updated = session.clone();
        updated.status = SessionStatus::Running;
        store.update(updated)?;
        // checkpoint 读取与 SessionStore 共用同一把锁：先取能力再从持久化层读。
        let loaded_checkpoint = match store.checkpoint_store() {
            Some(cp_store) => cp_store.latest_checkpoint(id),
            None => Ok(None),
        };
        drop(store);

        self.running_tokens
            .lock()
            .unwrap()
            .insert(id.to_string(), token.clone());

        // 会话维度裁剪器：共享实例作为工厂时取该会话专属实例（索引按 session 隔离），
        // 否则复用传入的共享实例。
        let context_trimmer = context_trimmer
            .session_trimmer(id)
            .unwrap_or_else(|| Arc::clone(context_trimmer));

        let mut ctx = AgentLoopContext {
            session_id: id.to_string(),
            history: session.history,
            working_dir: session.project_path,
            config: session.config,
            cancel_token: token,
            context_trimmer,
            global_tx,
            permission_rules,
            bash_confirm_mode,
            agent_kind: crate::agent::AgentKind::Primary,
            depth: 0,
            parent_session_id: session.parent_id.clone().unwrap_or_else(|| id.to_string()),
            anchor_prompt_tokens: None,
            pending_append_tokens: 0,
            next_message_seq: 0,
            checkpoint: None,
            system_tokens_override: None,
            compaction: crate::compaction::CompactionPolicy::default(),
            event_publisher: None,
            turn_start_index: 0,
            turn_fold_state: crate::compaction::TurnFoldState::default(),
            in_turn_compactor,
            in_turn_echo: None,
        };
        // 恢复的历史消息 message_id 均为 0，启动时按顺序补齐并续上计数器。
        ctx.seed_message_ids();
        // message_id 补齐后边界指纹才可比对，故 checkpoint 注入放在 seed 之后。
        apply_loaded_checkpoint(&mut ctx, loaded_checkpoint);
        Ok(ctx)
    }

    /// 结束 agent 循环，切换会话状态，清理 token
    pub fn finish_loop(&self, id: &str, status: SessionStatus) -> Result<(), SessionError> {
        let mut store = self.store.lock().unwrap();
        let mut session = store.get(id)?;
        session.status = status;
        store.update(session)?;
        drop(store);

        self.running_tokens.lock().unwrap().remove(id);
        Ok(())
    }

    /// 追加消息到会话历史
    pub fn append_message(&self, id: &str, msg: Message) -> Result<(), SessionError> {
        let mut store = self.store.lock().unwrap();
        store.append_message(id, msg)
    }

    /// 更新会话的 LLM 配置
    pub fn update_config(&self, id: &str, config: LlmConfig) -> Result<(), SessionError> {
        let mut store = self.store.lock().unwrap();
        let mut session = store.get(id)?;
        session.config = config;
        store.update(session)
    }

    /// 追加内容到会话的 system_prompt_template
    pub fn append_system_prompt_template(&self, id: &str, extra: &str) -> Result<(), SessionError> {
        if extra.is_empty() {
            return Ok(());
        }
        let mut store = self.store.lock().unwrap();
        let mut session = store.get(id)?;
        session.system_prompt_template.push_str("\n\n");
        session.system_prompt_template.push_str(extra);
        store.update(session)
    }

    /// 列出所有会话
    pub fn list(&self) -> Result<Vec<Session>, SessionError> {
        let store = self.store.lock().unwrap();
        store.list()
    }

    /// 获取单个会话
    pub fn get(&self, id: &str) -> Result<Session, SessionError> {
        let store = self.store.lock().unwrap();
        store.get(id)
    }

    /// 获取会话的全部消息
    pub fn get_messages(&self, id: &str) -> Result<Vec<Message>, SessionError> {
        let store = self.store.lock().unwrap();
        store.get_messages(id)
    }

    /// 轻量查询：仅获取会话的 system_prompt_template（避免全量加载消息）
    pub fn get_system_prompt(&self, id: &str) -> Result<String, SessionError> {
        let store = self.store.lock().unwrap();
        store.get_system_prompt(id)
    }

    /// 获取指定父 session 的所有子 session（直接代理 SessionStore.list_child_sessions）
    pub fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<Session>, SessionError> {
        let store = self.store.lock().unwrap();
        store.list_child_sessions(parent_id)
    }

    /// 取消运行中的 agent（取消 CancellationToken）
    /// 如果 session 未在运行中，则为 no-op
    pub fn cancel_agent(&self, id: &str) {
        if let Some(token) = self.running_tokens.lock().unwrap().remove(id) {
            token.cancel();
        }
    }

    /// 只读查询：按会话 id 判断是否存在在途循环的取消令牌
    pub fn has_inflight_loop(&self, session_id: &str) -> bool {
        self.running_tokens.lock().unwrap().contains_key(session_id)
    }

    /// 检查工具是否已被审批（Always Allow）
    pub fn is_tool_approved(&self, session_id: &str, tool_name: &str) -> bool {
        let store = self.store.lock().unwrap();
        match store.get(session_id) {
            Ok(session) => session.approved_tools.contains(tool_name),
            Err(_) => false,
        }
    }

    /// 将工具加入已审批集合（Always Allow）
    pub fn add_approved_tool(&self, session_id: &str, tool_name: &str) -> Result<(), SessionError> {
        let mut store = self.store.lock().unwrap();
        let mut session = store.get(session_id)?;
        session.approved_tools.insert(tool_name.to_string());
        store.update(session)
    }

    /// 记录一次工具审批决策到独立审计表（不进入对话历史）。
    ///
    /// 底层 `SessionStore` 若实现 `approval_store()`（如 SQLite），这里转发；
    /// 不支持时返回明确错误。取锁后先取能力再调用，避免与 store 内部锁重复获取。
    pub fn record_approval(
        &self,
        rec: crate::approval::ApprovalRecord,
    ) -> Result<(), SessionError> {
        let store = self.store.lock().unwrap();
        match store.approval_store() {
            Some(approval_store) => approval_store.insert_approval(&rec),
            None => Err(SessionError::Other(
                "session store does not support approval decisions".to_string(),
            )),
        }
    }

    /// 读取某会话的全部审批决策（按写入顺序）。
    ///
    /// 底层 `SessionStore` 不支持审批存储，或读取失败时返回空 `Vec` 并记 WARN，
    /// 而非向上报错——回放能正常继续，仅缺少审批展示帧。
    pub fn list_approvals(&self, session_id: &str) -> Vec<crate::approval::ApprovalRecord> {
        let store = self.store.lock().unwrap();
        match store.approval_store() {
            Some(approval_store) => match approval_store.list_approvals(session_id) {
                Ok(records) => records,
                Err(e) => {
                    tracing::warn!(
                        session_id = %session_id,
                        error = %e,
                        "failed to list approval decisions; replay continues without them"
                    );
                    Vec::new()
                }
            },
            None => {
                tracing::warn!(
                    session_id = %session_id,
                    "session store does not support approval decisions; replay continues without them"
                );
                Vec::new()
            }
        }
    }
}

/// `SessionManager` 直接作为 [`crate::compaction::CheckpointStore`] 使用。
///
/// daemon 侧压缩执行器需要一份 `Send + Sync` 的 checkpoint 句柄；底层
/// `SessionStore` 若实现 `checkpoint_store()`（如 SQLite），这里转发；
/// 不支持时读操作返回 `None`/空、写操作明确报错。
impl crate::compaction::CheckpointStore for SessionManager {
    fn latest_checkpoint(
        &self,
        session_id: &str,
    ) -> Result<Option<crate::compaction::CompactionCheckpoint>, SessionError> {
        let store = self.store.lock().unwrap();
        match store.checkpoint_store() {
            Some(checkpoint_store) => checkpoint_store.latest_checkpoint(session_id),
            None => Ok(None),
        }
    }

    fn insert_checkpoint(
        &self,
        checkpoint: &crate::compaction::CompactionCheckpoint,
    ) -> Result<(), SessionError> {
        let store = self.store.lock().unwrap();
        match store.checkpoint_store() {
            Some(checkpoint_store) => checkpoint_store.insert_checkpoint(checkpoint),
            None => Err(SessionError::Other(
                "session store does not support checkpoints".to_string(),
            )),
        }
    }

    fn list_checkpoints(
        &self,
        session_id: &str,
    ) -> Result<Vec<crate::compaction::CompactionCheckpoint>, SessionError> {
        let store = self.store.lock().unwrap();
        match store.checkpoint_store() {
            Some(checkpoint_store) => checkpoint_store.list_checkpoints(session_id),
            None => Ok(Vec::new()),
        }
    }
}

/// 把恢复路径加载到的 checkpoint 应用到新建的 loop context。
///
/// 校验规则（任一不通过即回退全量历史，并清空账本锚点）：
/// - `latest_checkpoint` 读取失败；
/// - `up_to_index == 0` 或 `> history.len()`（越界 / 空摘要，无发送价值）；
/// - 边界指纹缺失或不等于 `checkpoint.boundary_fingerprint`
///   （历史被编辑、截断顺序变化等）。
///
/// 无 checkpoint 记录时保持现状，不产生告警。
pub(crate) fn apply_loaded_checkpoint(
    ctx: &mut crate::agent::AgentLoopContext,
    loaded: Result<Option<crate::compaction::CompactionCheckpoint>, SessionError>,
) {
    let cp = match loaded {
        Ok(Some(cp)) => cp,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(
                session_id = %ctx.session_id,
                error = %e,
                "failed to load compaction checkpoint; falling back to full history"
            );
            ctx.reset_usage_anchor();
            return;
        }
    };

    if cp.up_to_index == 0 || cp.up_to_index > ctx.history.len() {
        tracing::warn!(
            session_id = %ctx.session_id,
            up_to_index = cp.up_to_index,
            history_len = ctx.history.len(),
            "compaction checkpoint out of range; falling back to full history"
        );
        ctx.checkpoint = None;
        ctx.reset_usage_anchor();
        return;
    }

    let actual = crate::compaction::boundary_fingerprint(&ctx.history, cp.up_to_index);
    match actual {
        Some(fp) if fp == cp.boundary_fingerprint => ctx.checkpoint = Some(cp),
        other => {
            tracing::warn!(
                session_id = %ctx.session_id,
                up_to_index = cp.up_to_index,
                expected = %cp.boundary_fingerprint,
                actual = ?other,
                "compaction checkpoint fingerprint mismatch; falling back to full history"
            );
            ctx.checkpoint = None;
            ctx.reset_usage_anchor();
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
