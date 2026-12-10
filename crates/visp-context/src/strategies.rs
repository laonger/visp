//! 三剪裁策略：识别可被占位符替换的上下文条目。
//!
//! 所有策略只读遍历索引快照（[`PruneScanContext`]），不关心 history；
//! 是否真正剪裁、剪多少由引擎（`engine` 模块）按预算决定。
//!
//! 设计见 `docs/design/2026-12-10-context-pruning-design.md` §5.3、§5.4。

use crate::index::{ContextEntry, EntryId, EntryState, ResourceRef, Revision};

/// 剪裁原因，决定占位符文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PruneReason {
    /// 文件已被写入，读取内容过期。
    StaleFile,
    /// 被更新的相同查询结果替代。
    Superseded,
    /// 工作区变化后查询结果过期。
    QueryStale,
}

impl PruneReason {
    /// 占位符中的原因描述。
    pub fn description(self) -> &'static str {
        match self {
            PruneReason::StaleFile => "file content has changed",
            PruneReason::Superseded => "superseded by a newer identical result",
            PruneReason::QueryStale => "query results may be outdated",
        }
    }
}

/// 单个剪裁候选。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneCandidate {
    pub message_id: u64,
    pub entry_id: EntryId,
    pub reason: PruneReason,
    /// 越小越优先（1 最高）。
    pub priority: u8,
}

/// 策略扫描上下文：引擎持锁快照后的条目列表与当前 revision。
pub struct PruneScanContext<'a> {
    pub entries: &'a [ContextEntry],
    pub current_revision: Revision,
}

/// 剪裁策略：从索引快照中收集候选。
pub trait PruneStrategy {
    fn name(&self) -> &'static str;
    fn collect(&self, ctx: &PruneScanContext<'_>) -> Vec<PruneCandidate>;
}

fn candidate(entry: &ContextEntry, reason: PruneReason, priority: u8) -> PruneCandidate {
    PruneCandidate {
        message_id: entry.message_id,
        entry_id: entry.id,
        reason,
        priority,
    }
}

/// 策略 1：文件读取内容过期（priority 1，最高）。
pub struct StaleFilePruner;

impl PruneStrategy for StaleFilePruner {
    fn name(&self) -> &'static str {
        "stale_file"
    }

    fn collect(&self, ctx: &PruneScanContext<'_>) -> Vec<PruneCandidate> {
        let mut out: Vec<PruneCandidate> = ctx
            .entries
            .iter()
            .filter(|entry| {
                entry.prunable
                    && entry.state == EntryState::Stale
                    && matches!(entry.resource, Some(ResourceRef::File { .. }))
            })
            .map(|entry| candidate(entry, PruneReason::StaleFile, 1))
            .collect();
        out.sort_by_key(|c| c.priority);
        out
    }
}

/// 策略 2：被更新的相同查询结果替代（priority 2）。
pub struct DuplicatePruner;

impl PruneStrategy for DuplicatePruner {
    fn name(&self) -> &'static str {
        "duplicate"
    }

    fn collect(&self, ctx: &PruneScanContext<'_>) -> Vec<PruneCandidate> {
        let mut out: Vec<PruneCandidate> = ctx
            .entries
            .iter()
            .filter(|entry| {
                entry.prunable
                    && entry.state == EntryState::Superseded
                    && matches!(entry.resource, Some(ResourceRef::Query { .. }))
            })
            .map(|entry| candidate(entry, PruneReason::Superseded, 2))
            .collect();
        out.sort_by_key(|c| c.priority);
        out
    }
}

/// 策略 3：工作区变化导致查询结果过期（priority 3）。
pub struct QueryStalePruner;

impl PruneStrategy for QueryStalePruner {
    fn name(&self) -> &'static str {
        "query_stale"
    }

    fn collect(&self, ctx: &PruneScanContext<'_>) -> Vec<PruneCandidate> {
        let mut out: Vec<PruneCandidate> = ctx
            .entries
            .iter()
            .filter(|entry| {
                entry.prunable
                    && entry.state == EntryState::Stale
                    && matches!(entry.resource, Some(ResourceRef::Query { .. }))
            })
            .map(|entry| candidate(entry, PruneReason::QueryStale, 3))
            .collect();
        out.sort_by_key(|c| c.priority);
        out
    }
}

#[cfg(test)]
#[path = "strategies_tests.rs"]
mod tests;
