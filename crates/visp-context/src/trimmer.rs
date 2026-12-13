//! `PruningTrimmer`：调度剪裁引擎，在发送副本上执行占位符替换。
//!
//! 每次 LLM 调用前由调用方注入：
//! 1. 用与引擎共享的 [`compute_deficit`] 判断是否超预算；
//! 2. 超预算时由 [`PruningEngine::prune`] 产出候选替换计划；
//! 3. 在 history 的副本上原地替换 tool 结果正文为占位符（条数/role/tool_call_id 不变）；
//! 4. 同步索引条目为 `Pruned`，并把替换登记为待回写项（[`ContextTrimmer::take_writebacks`]），
//!    由调用方在发送前落回 history 原件（原文转存 `Message.pruned_original` 供摘要读取）；
//! 5. 回收不足时委托 [`DefaultContextTrimmer`] 兜底。
//!
//! 设计见 `docs/design/2026-12-10-context-pruning-design.md` §5.4。

use std::sync::{Arc, Mutex};

use visp_core::context::{ContextTrimmer, TrimContext, TrimWriteback};
use visp_core::message::{Message, Role, estimate_message_tokens};

use crate::DefaultContextTrimmer;
use crate::engine::{PruneReplacement, PruningEngine, compute_deficit};
use crate::index::{ContextIndex, EntryId};

/// 基于索引的剪裁器：优先以占位符替换过期工具输出，回收不足时回退到
/// [`DefaultContextTrimmer`]（仅截断 + keep_head_and_tail）。
pub struct PruningTrimmer {
    index: Arc<ContextIndex>,
    engine: PruningEngine,
    fallback: DefaultContextTrimmer,
    /// 本次 `trim` 产生、待调用方回写 history 原件的占位符替换。
    writebacks: Mutex<Vec<TrimWriteback>>,
}

impl PruningTrimmer {
    /// 使用默认兜底 trimmer 构造。
    pub fn new(index: ContextIndex, engine: PruningEngine) -> Self {
        Self::from_shared(Arc::new(index), engine)
    }

    /// 与事件记录侧共享同一索引句柄的构造方式（per-session 装配使用）。
    pub fn from_shared(index: Arc<ContextIndex>, engine: PruningEngine) -> Self {
        Self {
            index,
            engine,
            fallback: DefaultContextTrimmer::default(),
            writebacks: Mutex::new(Vec::new()),
        }
    }

    /// 显式指定兜底 trimmer。
    pub fn with_fallback(
        index: ContextIndex,
        engine: PruningEngine,
        fallback: DefaultContextTrimmer,
    ) -> Self {
        Self {
            index: Arc::new(index),
            engine,
            fallback,
            writebacks: Mutex::new(Vec::new()),
        }
    }

    /// 关联的索引句柄。
    pub fn index(&self) -> &ContextIndex {
        self.index.as_ref()
    }

    /// 共享的索引句柄（事件记录侧与裁剪器共用同一实例）。
    pub fn index_arc(&self) -> Arc<ContextIndex> {
        Arc::clone(&self.index)
    }

    /// 收集实际生效的占位符替换，供调用方回写 history 原件（P0-1）。
    fn record_writebacks(&self, result: &[Message], replacements: &[PruneReplacement]) {
        let mut writebacks = self.writebacks.lock().unwrap();
        for replacement in replacements {
            if writebacks
                .iter()
                .any(|writeback| writeback.message_id == replacement.message_id)
            {
                continue;
            }
            let applied = result.iter().any(|message| {
                message.role == Role::Tool
                    && message.message_id == replacement.message_id
                    && message.content == replacement.placeholder
            });
            if applied {
                writebacks.push(TrimWriteback {
                    message_id: replacement.message_id,
                    placeholder: replacement.placeholder.clone(),
                });
            }
        }
    }

    /// 在 history 副本上应用占位符替换，返回需要标记为 `Pruned` 的条目 id。
    ///
    /// 仅替换 `role == Tool` 且 `message_id` 匹配的消息；其余情况安全跳过。
    /// `role` / `tool_call_id` / `tool_calls` / 消息条数与顺序均保持不变。
    pub(crate) fn apply_replacements(
        &self,
        history: &mut [Message],
        replacements: &[PruneReplacement],
    ) -> Vec<EntryId> {
        let mut pruned = Vec::new();
        for replacement in replacements {
            let Some(message) = history
                .iter_mut()
                .find(|m| m.role == Role::Tool && m.message_id == replacement.message_id)
            else {
                // 非 tool 消息或已从历史中消失：跳过该替换并继续。
                continue;
            };
            if message.content == replacement.placeholder {
                continue;
            }
            message.content.clone_from(&replacement.placeholder);
            message.estimated_tokens = estimate_message_tokens(message);
            pruned.extend(self.index.entries_for_message(replacement.message_id));
        }
        pruned
    }
}

impl ContextTrimmer for PruningTrimmer {
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message> {
        // 每次 trim 重新收集回写；上一轮未取走的回写不应延续到本轮。
        self.writebacks.lock().unwrap().clear();

        // 先截断、再判预算：快路径同样执行 8000 字符工具输出截断（P0-4），
        // 预算/锚点口径基于截断后的实际发送内容。
        let mut truncated = input.history.to_vec();
        crate::truncate_tool_messages(&mut truncated, self.fallback.tool_output_max_chars);

        let view = TrimContext {
            history: &truncated,
            anchor_prompt_tokens: input.anchor_prompt_tokens,
            pending_append_tokens: input.pending_append_tokens,
            system_tokens: input.system_tokens,
            max_context_tokens: input.max_context_tokens,
            output_reserve: input.output_reserve,
        };

        let Some(deficit) = compute_deficit(&view, self.engine.safety_margin_tokens) else {
            // 不超预算：返回截断后的副本，不触碰 history 原件。
            return truncated;
        };

        let plan = self.engine.prune(&view, &self.index, &truncated);

        let mut result = truncated;
        let pruned = self.apply_replacements(&mut result, &plan.replacements);
        self.index.mark_pruned(&pruned);

        // 候选回收不足以覆盖缺口 → 在已剪裁副本上再跑兜底。
        let result = if plan.reclaimed_tokens < deficit {
            let fallback_input = TrimContext {
                history: &result,
                anchor_prompt_tokens: input.anchor_prompt_tokens,
                pending_append_tokens: input.pending_append_tokens,
                system_tokens: input.system_tokens,
                max_context_tokens: input.max_context_tokens,
                output_reserve: input.output_reserve,
            };
            self.fallback.trim(fallback_input)
        } else {
            result
        };

        // 只回写实际出现在发送视图中的替换（被兜底丢弃的消息不回写）。
        self.record_writebacks(&result, &plan.replacements);
        result
    }

    fn take_writebacks(&self) -> Vec<TrimWriteback> {
        std::mem::take(&mut *self.writebacks.lock().unwrap())
    }
}

#[cfg(test)]
#[path = "trimmer_tests.rs"]
mod tests;
