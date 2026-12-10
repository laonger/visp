//! 上下文索引（ContextIndex）
//!
//! 为工具结果建立内存索引，供后续剪裁策略判断哪些历史消息可以被替换为占位符。
//! 索引不持久化；会话恢复时通过 [`ContextIndex::rebuild`] 从 history 重建。
//!
//! 设计见 `docs/design/2026-12-10-context-pruning-design.md` §4、§5.1。

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::RwLock;

use visp_core::message::{Message, Role};

/// 索引条目 id（从 1 开始自增）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(pub u64);

/// 工作区 revision（从 1 开始）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Revision(pub u64);

/// 条目状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    /// 引用资源仍有效（不会被剪裁）。
    Active,
    /// 已被同 revision 内相同指纹的新条目替代。
    Superseded,
    /// 引用资源版本已变化，内容可能过期。
    Stale,
    /// 已被剪裁（正文已替换为占位符），终态。
    Pruned,
}

/// 条目引用的资源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceRef {
    /// 文件读取（`read_file` / `list_files`）。
    File {
        /// 归一化后的路径。
        path: String,
        /// 该次工具输出内容的 hash（V1 简化：即文件版本）。
        version_hash: u64,
        /// 部分读取的行范围；`u64::MAX` 表示读到文件末尾。
        line_range: Option<(u64, u64)>,
    },
    /// 查询类工具（`grep` / `glob` / `fetch_web` / `codegraph_*` / `skill`）。
    Query {
        /// 工具名（区分不同查询语义）。
        kind: String,
        /// 归一化参数指纹（不含输出，用于 Superseded 判定）。
        params_fingerprint: u64,
    },
    /// 命令类（`bash` 输出）。不可被 Duplicate/Superseded 剪裁，只能 Stale。
    Command { command: String },
}

/// 索引条目元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEntry {
    pub id: EntryId,
    pub state: EntryState,
    /// 参数解析失败时为 `None`（降级条目，永不可剪）。
    pub resource: Option<ResourceRef>,
    /// 关联的 `Message.message_id`。
    pub message_id: u64,
    pub tool_name: String,
    /// 创建时的工作区 revision。
    pub created_revision: u64,
    /// 最近一次失效该条目所引用文件的 revision。
    pub last_write_revision: Option<u64>,
    /// 被哪个条目替代（Superseded 时指向新条目）。
    pub superseded_by: Option<EntryId>,
    /// 查询类/命令类输出的去重指纹（不含文件读取）。
    pub fingerprint: Option<u64>,
    /// 是否可能被剪裁；降级条目恒为 false。
    pub prunable: bool,
}

/// 索引事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextEvent {
    /// 一次工具调用完成（成功与失败都会到达）。
    ToolCompleted {
        message_id: u64,
        tool_name: String,
        /// 工具调用参数（原始 JSON 字符串）。
        arguments_json: String,
        /// 工具输出内容。
        output: String,
    },
    /// `write_file` / `edit_file` 成功。
    FileWritten { path: String },
    /// 任何 `bash` 命令执行完成（无论成败）。
    WorkspaceChanged,
}

/// 上下文索引。内部由 `RwLock` 保护，可被 `Arc` 共享。
pub struct ContextIndex {
    inner: RwLock<IndexInner>,
}

#[derive(Default)]
struct IndexInner {
    entries: HashMap<EntryId, ContextEntry>,
    /// 归一化路径 → 最近一次已知版本（写入后移除）。
    path_versions: HashMap<String, u64>,
    /// 归一化路径 → 读取类条目 id。
    path_entries: HashMap<String, Vec<EntryId>>,
    /// 指纹 → 条目 id。
    fingerprint_index: HashMap<u64, Vec<EntryId>>,
    current_revision: u64,
    next_entry_id: u64,
    /// 会话恢复重建时记录已消费历史位置的上界。
    next_message_seq: u64,
}

impl IndexInner {
    fn next_id(&mut self) -> EntryId {
        let id = EntryId(self.next_entry_id);
        self.next_entry_id += 1;
        id
    }
}

/// 根据一次工具输出建立索引条目并维护各反向索引。
///
/// `created_revision` 由调用方决定（实时事件为当前 revision，会话恢复为 0）；
/// `supersede_duplicates` 为 false 时不做同 revision 指纹去重（恢复路径全保留 Active）。
fn insert_entry(
    inner: &mut IndexInner,
    message_id: u64,
    tool_name: &str,
    arguments_json: &str,
    output: &str,
    created_revision: u64,
    supersede_duplicates: bool,
) -> EntryId {
    let analysis = analyze(tool_name, arguments_json, output);
    let fingerprint = analysis
        .canonical_args
        .as_ref()
        .map(|canonical| hash_text(&format!("{tool_name}|{canonical}|{output}")));
    let prunable = analysis.resource.is_some();
    let is_query = matches!(analysis.resource, Some(ResourceRef::Query { .. }));

    let id = inner.next_id();

    if let Some(fp) = fingerprint {
        // 同 revision 内相同指纹 → 旧查询条目 Superseded（命令类不可被去重剪裁）。
        if supersede_duplicates && is_query {
            let old_ids = inner
                .fingerprint_index
                .get(&fp)
                .cloned()
                .unwrap_or_default();
            for old_id in old_ids {
                if let Some(old) = inner.entries.get_mut(&old_id)
                    && old.state == EntryState::Active
                    && old.created_revision == created_revision
                {
                    old.state = EntryState::Superseded;
                    old.superseded_by = Some(id);
                }
            }
        }
        inner.fingerprint_index.entry(fp).or_default().push(id);
    }

    if let Some(ResourceRef::File {
        path, version_hash, ..
    }) = &analysis.resource
    {
        inner.path_versions.insert(path.clone(), *version_hash);
        inner.path_entries.entry(path.clone()).or_default().push(id);
    }

    // write/edit 成功后的路径版本登记（version_hash 取该次输出内容 hash）。
    if let Some(path) = &analysis.write_path {
        inner.path_versions.insert(path.clone(), hash_text(output));
    }

    inner.entries.insert(
        id,
        ContextEntry {
            id,
            state: EntryState::Active,
            resource: analysis.resource,
            message_id,
            tool_name: tool_name.to_string(),
            created_revision,
            last_write_revision: None,
            superseded_by: None,
            fingerprint,
            prunable,
        },
    );
    id
}

impl ContextIndex {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(IndexInner {
                next_entry_id: 1,
                ..IndexInner::default()
            }),
        }
    }

    /// 从会话历史重建索引（保守初始化）。
    ///
    /// 遍历 assistant 消息的 `tool_calls` 与后续 tool 结果消息（按 `tool_call_id` 配对）
    /// 反解参数重建条目。所有条目 `created_revision = 0` 且状态为 `Active`，
    /// `current_revision = 0`，恢复后首轮不会误标 Stale；`Pruned` 状态不持久化。
    pub fn rebuild(history: &[Message]) -> Self {
        let index = Self::new();

        let mut calls: HashMap<String, (String, String)> = HashMap::new();
        for message in history {
            if let Some(tool_calls) = &message.tool_calls {
                for call in tool_calls {
                    calls.insert(call.id.clone(), (call.name.clone(), call.arguments.clone()));
                }
            }
        }

        let mut inner = index.write();
        for (position, message) in history.iter().enumerate() {
            if message.role != Role::Tool {
                continue;
            }
            let Some(call_id) = &message.tool_call_id else {
                continue;
            };
            let Some((tool_name, arguments)) = calls.get(call_id) else {
                continue;
            };
            // 优先使用消息自身的稳定 id；旧数据/构造消息缺少 id（0）时用历史位置兜底。
            let message_id = if message.message_id != 0 {
                message.message_id
            } else {
                position as u64 + 1
            };
            inner.next_message_seq = inner.next_message_seq.max(message_id + 1);
            insert_entry(
                &mut inner,
                message_id,
                tool_name,
                arguments,
                &message.content,
                0,
                false,
            );
        }
        inner.current_revision = 0;
        drop(inner);
        index
    }

    /// 当前工作区 revision。
    pub fn current_revision(&self) -> Revision {
        Revision(self.read().current_revision)
    }

    /// 条目总数。
    pub fn len(&self) -> usize {
        self.read().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 按 id 查询条目快照。
    pub fn entry(&self, id: EntryId) -> Option<ContextEntry> {
        self.read().entries.get(&id).cloned()
    }

    /// 全部条目快照（按 id 升序）。
    pub fn entries(&self) -> Vec<ContextEntry> {
        let mut entries: Vec<ContextEntry> = self.read().entries.values().cloned().collect();
        entries.sort_by_key(|entry| entry.id);
        entries
    }

    /// 某路径的全部读取条目 id。
    pub fn entries_for_path(&self, path: &str) -> Vec<EntryId> {
        let path = normalize_path(path);
        self.read()
            .path_entries
            .get(&path)
            .cloned()
            .unwrap_or_default()
    }

    /// 某消息关联的全部条目 id（entry ↔ message 反向查）。
    pub fn entries_for_message(&self, message_id: u64) -> Vec<EntryId> {
        let mut ids: Vec<EntryId> = self
            .read()
            .entries
            .values()
            .filter(|entry| entry.message_id == message_id)
            .map(|entry| entry.id)
            .collect();
        ids.sort();
        ids
    }

    /// 某指纹关联的全部条目 id。
    pub fn entries_for_fingerprint(&self, fingerprint: u64) -> Vec<EntryId> {
        self.read()
            .fingerprint_index
            .get(&fingerprint)
            .cloned()
            .unwrap_or_default()
    }

    /// 某路径当前已知版本。
    pub fn path_version(&self, path: &str) -> Option<u64> {
        let path = normalize_path(path);
        self.read().path_versions.get(&path).copied()
    }

    /// 将条目状态推进到 `Pruned`（终态）。
    ///
    /// 仅 `Active` / `Stale` / `Superseded` 可被标记；已 `Pruned` 的条目保持不变，
    /// `revision` 不递增。
    pub fn mark_pruned(&self, entry_ids: &[EntryId]) {
        let mut inner = self.write();
        for id in entry_ids {
            let Some(entry) = inner.entries.get_mut(id) else {
                continue;
            };
            if matches!(
                entry.state,
                EntryState::Active | EntryState::Stale | EntryState::Superseded
            ) {
                entry.state = EntryState::Pruned;
            }
        }
    }

    /// 处理一个索引事件。
    pub fn handle(&self, event: ContextEvent) {
        match event {
            ContextEvent::ToolCompleted {
                message_id,
                tool_name,
                arguments_json,
                output,
            } => self.on_tool_completed(message_id, &tool_name, &arguments_json, &output),
            ContextEvent::FileWritten { path } => self.on_file_written(&path),
            ContextEvent::WorkspaceChanged => self.on_workspace_changed(),
        }
    }

    /// `write_file` / `edit_file` 成功：该路径读取条目失效、路径版本作废、revision +1。
    fn on_file_written(&self, path: &str) {
        let path = normalize_path(path);
        let mut inner = self.write();
        inner.current_revision += 1;
        let revision = inner.current_revision;

        if let Some(ids) = inner.path_entries.get(&path).cloned() {
            for id in ids {
                if let Some(entry) = inner.entries.get_mut(&id)
                    && entry.state == EntryState::Active
                {
                    entry.state = EntryState::Stale;
                    entry.last_write_revision = Some(revision);
                }
            }
        }
        inner.path_versions.remove(&path);
    }

    /// `bash` 执行完成：revision +1，仅查询类条目失效（D1：文件读取不标）。
    fn on_workspace_changed(&self) {
        let mut inner = self.write();
        inner.current_revision += 1;
        for entry in inner.entries.values_mut() {
            if entry.state == EntryState::Active
                && matches!(entry.resource, Some(ResourceRef::Query { .. }))
            {
                entry.state = EntryState::Stale;
            }
        }
    }

    fn on_tool_completed(
        &self,
        message_id: u64,
        tool_name: &str,
        arguments_json: &str,
        output: &str,
    ) {
        let mut inner = self.write();
        let created_revision = inner.current_revision;
        insert_entry(
            &mut inner,
            message_id,
            tool_name,
            arguments_json,
            output,
            created_revision,
            true,
        );
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, IndexInner> {
        self.inner.read().expect("ContextIndex 读锁被毒化")
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, IndexInner> {
        self.inner.write().expect("ContextIndex 写锁被毒化")
    }
}

impl Default for ContextIndex {
    fn default() -> Self {
        Self::new()
    }
}

// ========== 参数提取 ==========

/// 工具分类，决定条目类别与剪裁资格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolClass {
    FileRead,
    Query,
    Command,
    Write,
    Unknown,
}

fn classify(tool_name: &str) -> ToolClass {
    match tool_name {
        "read_file" | "list_files" => ToolClass::FileRead,
        "grep" | "glob" | "fetch_web" | "skill" => ToolClass::Query,
        "bash" => ToolClass::Command,
        "write_file" | "edit_file" => ToolClass::Write,
        name if name.starts_with("codegraph_") => ToolClass::Query,
        _ => ToolClass::Unknown,
    }
}

/// 参数提取结果。
struct Analysis {
    /// 参数解析失败时为 `None`（降级条目）。
    resource: Option<ResourceRef>,
    /// 查询类/命令类的归一化参数（用于指纹）。
    canonical_args: Option<String>,
    /// write/edit 的路径（用于路径版本登记）。
    write_path: Option<String>,
}

impl Analysis {
    fn degraded() -> Self {
        Self {
            resource: None,
            canonical_args: None,
            write_path: None,
        }
    }
}

fn analyze(tool_name: &str, arguments_json: &str, output: &str) -> Analysis {
    let parsed = parse_json(arguments_json);
    let Some(map) = parsed.as_ref().and_then(json_object) else {
        return Analysis::degraded();
    };

    match classify(tool_name) {
        ToolClass::FileRead => {
            let raw_path = if tool_name == "list_files" {
                json_str(map, "path")
                    .filter(|path| !path.is_empty())
                    .unwrap_or(".")
                    .to_string()
            } else {
                match json_str(map, "path") {
                    Some(path) => path.to_string(),
                    None => return Analysis::degraded(),
                }
            };
            let path = normalize_path(&raw_path);
            let line_range = if tool_name == "read_file" {
                read_line_range(map)
            } else {
                None
            };
            Analysis {
                resource: Some(ResourceRef::File {
                    path,
                    version_hash: hash_text(output),
                    line_range,
                }),
                canonical_args: None,
                write_path: None,
            }
        }
        ToolClass::Query => {
            let Some(canonical) = canonical_query_args(tool_name, map) else {
                return Analysis::degraded();
            };
            let params_fingerprint = hash_text(&format!("{tool_name}|{canonical}"));
            Analysis {
                resource: Some(ResourceRef::Query {
                    kind: tool_name.to_string(),
                    params_fingerprint,
                }),
                canonical_args: Some(canonical),
                write_path: None,
            }
        }
        ToolClass::Command => {
            let Some(command) = json_str(map, "command") else {
                return Analysis::degraded();
            };
            Analysis {
                resource: Some(ResourceRef::Command {
                    command: command.to_string(),
                }),
                canonical_args: Some(format!("command={command}")),
                write_path: None,
            }
        }
        ToolClass::Write => {
            let Some(path) = json_str(map, "path") else {
                return Analysis::degraded();
            };
            Analysis {
                resource: None,
                canonical_args: None,
                write_path: Some(normalize_path(path)),
            }
        }
        ToolClass::Unknown => Analysis::degraded(),
    }
}

/// 读取类工具的行范围。`u64::MAX` 表示读到文件末尾。
fn read_line_range(map: &HashMap<String, JsonValue>) -> Option<(u64, u64)> {
    let start = json_u64(map, "start_line");
    let end = json_u64(map, "end_line");
    if start.is_none() && end.is_none() {
        return None;
    }
    Some((start.unwrap_or(1), end.unwrap_or(u64::MAX)))
}

/// 查询类工具的归一化参数。缺字段返回 `None`（降级）。
fn canonical_query_args(tool_name: &str, map: &HashMap<String, JsonValue>) -> Option<String> {
    match tool_name {
        "grep" | "glob" => {
            let pattern = json_str(map, "pattern")?;
            let path = json_str(map, "path").unwrap_or("");
            Some(format!("pattern={pattern};path={path}"))
        }
        "fetch_web" => Some(format!("url={}", json_str(map, "url")?)),
        "skill" => Some(format!("name={}", json_str(map, "name")?)),
        name if name.starts_with("codegraph_") => {
            if let Some(query) = json_str(map, "query") {
                Some(format!("query={query}"))
            } else {
                canonical_flat_object(map)
            }
        }
        _ => None,
    }
}

/// 将平铺 JSON 对象的字符串/数字/布尔字段按 key 排序拼接，作为参数的保守归一化。
fn canonical_flat_object(map: &HashMap<String, JsonValue>) -> Option<String> {
    if map.is_empty() {
        return Some(String::new());
    }
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut parts = Vec::with_capacity(keys.len());
    for key in keys {
        let rendered = match &map[key] {
            JsonValue::String(value) => value.clone(),
            JsonValue::Number(value) => value.to_string(),
            JsonValue::Bool(value) => value.to_string(),
            _ => return None,
        };
        parts.push(format!("{key}={rendered}"));
    }
    Some(parts.join(";"))
}

/// 路径归一化：统一分隔符、去掉 `./` 前缀、去掉尾部 `/`（V1 不解析符号链接）。
fn normalize_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.to_string();
    }
    if normalized == "/" {
        return normalized;
    }
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        ".".to_string()
    } else {
        trimmed.to_string()
    }
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

// ========== 极简 JSON 解析 ==========
//
// `visp-context` 不直接依赖 serde_json，参数提取只需要读取平铺对象里的字符串与整数，
// 因此内置一个最小递归下降解析器；解析失败统一降级为不可剪裁条目。

#[derive(Debug, Clone)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(i64),
    String(String),
    Array,
    Object(HashMap<String, JsonValue>),
}

fn parse_json(input: &str) -> Option<JsonValue> {
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    parser.skip_ws();
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    Some(value)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl JsonParser<'_> {
    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn parse_value(&mut self) -> Option<JsonValue> {
        match self.peek()? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => {
                self.expect_literal(b"true")?;
                Some(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect_literal(b"false")?;
                Some(JsonValue::Bool(false))
            }
            b'n' => {
                self.expect_literal(b"null")?;
                Some(JsonValue::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => None,
        }
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Option<()> {
        if self.bytes.get(self.pos..self.pos + literal.len()) == Some(literal) {
            self.pos += literal.len();
            Some(())
        } else {
            None
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.bump()? != b'"' {
            return None;
        }
        let mut out = Vec::new();
        loop {
            match self.bump()? {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => match self.bump()? {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => self.parse_unicode_escape(&mut out)?,
                    _ => return None,
                },
                byte if byte < 0x20 => return None,
                byte => out.push(byte),
            }
        }
    }

    fn parse_unicode_escape(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let first = self.parse_hex4()?;
        let code = if (0xD800..=0xDBFF).contains(&first) {
            // 高代理项，必须紧跟 `\uXXXX` 低代理项。
            if self.bump()? != b'\\' || self.bump()? != b'u' {
                return None;
            }
            let second = self.parse_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&second) {
                return None;
            }
            0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
        } else {
            first
        };
        let ch = char::from_u32(code)?;
        let mut buffer = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        Some(())
    }

    fn parse_hex4(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = (self.bump()? as char).to_digit(16)?;
            value = value * 16 + digit;
        }
        Some(value)
    }

    fn parse_number(&mut self) -> Option<JsonValue> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let integer_start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == integer_start {
            return None;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let fraction_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == fraction_start {
                return None;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exponent_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exponent_start {
                return None;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        let value = text.parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        Some(JsonValue::Number(value as i64))
    }

    fn parse_object(&mut self) -> Option<JsonValue> {
        self.bump()?; // '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.bump();
            return Some(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump()? != b':' {
                return None;
            }
            self.skip_ws();
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_ws();
            match self.bump()? {
                b',' => continue,
                b'}' => return Some(JsonValue::Object(map)),
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<JsonValue> {
        self.bump()?; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.bump();
            return Some(JsonValue::Array);
        }
        loop {
            self.skip_ws();
            // 数组内容不参与参数提取，解析后丢弃即可（仍会校验结构合法性）。
            self.parse_value()?;
            self.skip_ws();
            match self.bump()? {
                b',' => continue,
                b']' => return Some(JsonValue::Array),
                _ => return None,
            }
        }
    }
}

fn json_object(value: &JsonValue) -> Option<&HashMap<String, JsonValue>> {
    if let JsonValue::Object(map) = value {
        Some(map)
    } else {
        None
    }
}

fn json_str<'a>(map: &'a HashMap<String, JsonValue>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(JsonValue::String(value)) => Some(value.as_str()),
        _ => None,
    }
}

fn json_u64(map: &HashMap<String, JsonValue>, key: &str) -> Option<u64> {
    match map.get(key) {
        Some(JsonValue::Number(value)) if *value >= 0 => Some(*value as u64),
        _ => None,
    }
}

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;
