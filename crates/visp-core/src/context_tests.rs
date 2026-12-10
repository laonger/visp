use super::*;
use crate::message::Message;
use std::sync::Mutex;

struct MockTrimmer;

impl ContextTrimmer for MockTrimmer {
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message> {
        input.history.to_vec()
    }
}

/// 记录最近一次 trim 收到的结构化入参，用于校验字段透传。
#[derive(Default)]
struct RecordingTrimmer {
    seen: Mutex<Option<SeenTrimContext>>,
}

#[derive(Debug, PartialEq)]
struct SeenTrimContext {
    anchor_prompt_tokens: Option<u32>,
    pending_append_tokens: i64,
    system_tokens: u32,
    max_context_tokens: u32,
    output_reserve: u32,
}

impl ContextTrimmer for RecordingTrimmer {
    fn trim(&self, input: TrimContext<'_>) -> Vec<Message> {
        *self.seen.lock().unwrap() = Some(SeenTrimContext {
            anchor_prompt_tokens: input.anchor_prompt_tokens,
            pending_append_tokens: input.pending_append_tokens,
            system_tokens: input.system_tokens,
            max_context_tokens: input.max_context_tokens,
            output_reserve: input.output_reserve,
        });
        input.history.to_vec()
    }
}

#[test]
fn test_context_trimmer_trait_object() {
    let trimmer: Box<dyn ContextTrimmer> = Box::new(MockTrimmer);
    let result = trimmer.trim(TrimContext {
        history: &[],
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        system_tokens: 0,
        max_context_tokens: 1000,
        output_reserve: 100,
    });
    assert!(result.is_empty());
}

#[test]
fn test_context_trimmer_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<MockTrimmer>();

    let trimmer: Box<dyn ContextTrimmer + Send + Sync> = Box::new(MockTrimmer);
    let _arc = std::sync::Arc::new(trimmer);
}

#[test]
fn test_trim_context_anchor_and_pending_visible_to_trimmer() {
    let trimmer = RecordingTrimmer::default();
    let messages = vec![Message::user("hello")];
    let result = trimmer.trim(TrimContext {
        history: &messages,
        anchor_prompt_tokens: Some(12_345),
        pending_append_tokens: -42,
        system_tokens: 300,
        max_context_tokens: 200_000,
        output_reserve: 8_192,
    });

    assert_eq!(result.len(), 1);
    let seen = trimmer.seen.lock().unwrap().take().unwrap();
    assert_eq!(seen.anchor_prompt_tokens, Some(12_345));
    assert_eq!(seen.pending_append_tokens, -42);
}

#[test]
fn test_trim_context_system_tokens_passed_independently() {
    let trimmer = RecordingTrimmer::default();
    trimmer.trim(TrimContext {
        history: &[],
        anchor_prompt_tokens: None,
        pending_append_tokens: 0,
        system_tokens: 777,
        max_context_tokens: 100_000,
        output_reserve: 4_096,
    });

    let seen = trimmer.seen.lock().unwrap().take().unwrap();
    // system_tokens 独立于 max_context_tokens / output_reserve 传入
    assert_eq!(seen.system_tokens, 777);
    assert_eq!(seen.max_context_tokens, 100_000);
    assert_eq!(seen.output_reserve, 4_096);
}

#[test]
fn test_noop_trimmer_passes_history_through() {
    let history = vec![
        Message::user("u1"),
        Message::assistant("a1"),
        Message::tool("result", "call_1"),
    ];
    let result = NoopTrimmer.trim(TrimContext {
        history: &history,
        anchor_prompt_tokens: Some(1),
        pending_append_tokens: 2,
        system_tokens: 3,
        max_context_tokens: 4,
        output_reserve: 5,
    });

    assert_eq!(result, history);
}
