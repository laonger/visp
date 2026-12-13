//! `PruningTrimmer`：调度剪裁引擎，在发送副本上执行占位符替换。
//!
//! 每次 LLM 调用前由调用方注入：
//! 1. 用与引擎共享的 [`compute_deficit`] 判断是否超预算；
//! 2. 超预算时由 [`PruningEngine::prune`] 产出候选替换计划；
//! 3. 在 history 的副本上原地替换 tool 结果正文为占位符（条数/role/tool_call_id 不变）；
//! 4. 同步索引条目为 `Pruned`，避免下一轮重复剪裁；
//! 5. 回收不足时委托 [`DefaultContextTrimmer`] 兜底。
//!
//! 设计见 `docs/design/2026-12-10-context-pruning-design.md` §5.4。

use visp_core::context::{ContextTrimmer, TrimContext};
use visp_core::message::{Message, Role, estimate_message_tokens};

use crate::DefaultContextTrimmer;
use crate::engine::{PruneReplacement, PruningEngine, compute_deficit};
use crate::index::{ContextIndex, EntryId};

/// 基于索引的剪裁器：优先以占位符替换过期工具输出，回收不足时回退到
/// [`DefaultContextTrimmer`]（仅截断 + keep_head_and_tail）。
pub struct PruningTrimmer {
    index: ContextIndex,
    engine: PruningEngine,
    fallback: DefaultContextTrimmer,
}

impl PruningTrimmer {
    /// 使用默认兜底 trimmer 构造。
    pub fn new(index: ContextIndex, engine: PruningEngine) -> Self {
        Self {
            index,
            engine,
            fallback: DefaultContextTrimmer::default(),
        }
    }

    /// 显式指定兜底 trimmer。
    pub fn with_fallback(
        index: ContextIndex,
        engine: PruningEngine,
        fallback: DefaultContextTrimmer,
    ) -> Self {
        Self {
            index,
            engine,
            fallback,
        }
    }

    /// 关联的索引句柄。
    pub fn index(&self) -> &ContextIndex {
        &self.index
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
        if plan.reclaimed_tokens < deficit {
            let fallback_input = TrimContext {
                history: &result,
                anchor_prompt_tokens: input.anchor_prompt_tokens,
                pending_append_tokens: input.pending_append_tokens,
                system_tokens: input.system_tokens,
                max_context_tokens: input.max_context_tokens,
                output_reserve: input.output_reserve,
            };
            return self.fallback.trim(fallback_input);
        }

        result
    }
}

#[cfg(test)]
#[path = "trimmer_tests.rs"]
mod tests;
