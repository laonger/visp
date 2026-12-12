//! compaction 测试共用的消息构造工具。

use visp_core::message::{Message, ToolCallRequest};

#[allow(dead_code)]
pub(crate) fn system(id: u64, content: &str) -> Message {
    let mut msg = Message::system(content);
    msg.message_id = id;
    msg
}

pub(crate) fn user(id: u64, content: &str) -> Message {
    let mut msg = Message::user(content);
    msg.message_id = id;
    msg
}

pub(crate) fn skip_user(id: u64, content: &str) -> Message {
    let mut msg = user(id, content);
    msg.skip_context = true;
    msg
}

pub(crate) fn assistant(id: u64, content: &str) -> Message {
    let mut msg = Message::assistant(content);
    msg.message_id = id;
    msg
}

pub(crate) fn assistant_with_calls(id: u64, content: &str, calls: &[(&str, &str)]) -> Message {
    let mut msg = assistant(id, content);
    msg.tool_calls = Some(
        calls
            .iter()
            .map(|(call_id, name)| ToolCallRequest {
                id: (*call_id).to_string(),
                name: (*name).to_string(),
                arguments: "{}".to_string(),
            })
            .collect(),
    );
    msg
}

pub(crate) fn tool(id: u64, call_id: &str, content: &str) -> Message {
    let mut msg = Message::tool(content, call_id);
    msg.message_id = id;
    msg.tool_name = Some("read_file".to_string());
    msg
}

pub(crate) fn with_tokens(mut msg: Message, tokens: u32) -> Message {
    msg.estimated_tokens = tokens;
    msg
}

/// 确定性 LCG，避免引入 proptest 依赖。
pub(crate) struct Lcg(u64);

impl Lcg {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1))
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    pub(crate) fn range(&mut self, upper: u64) -> u64 {
        if upper == 0 { 0 } else { self.next() % upper }
    }
}
