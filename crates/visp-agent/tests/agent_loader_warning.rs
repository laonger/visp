//! 验证零规则文件 agent 的加载警告。
//!
//! 放在独立测试二进制中：`tracing` 的 callsite interest 缓存是全局的，
//! 同二进制内其他测试线程会以「无 subscriber」状态求值同一 callsite，
//! 导致 thread-local subscriber 无法稳定收到事件。

use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use visp_agent::agent_loader::load_agents;

#[derive(Clone, Default)]
struct WarnCapture(Arc<Mutex<Vec<String>>>);

struct MessageVisitor(String);

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl<S: Subscriber> Layer<S> for WarnCapture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if *event.metadata().level() == tracing::Level::WARN {
            let mut visitor = MessageVisitor(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }
}

#[test]
fn test_agent_loader_warns_on_zero_permission_rules() {
    let dir = std::env::temp_dir().join(format!("agent_test_{}", uuid::Uuid::new_v4()));
    let agents_dir = dir.join(".visp/agents/");
    std::fs::create_dir_all(&agents_dir).unwrap();
    std::fs::write(
        agents_dir.join("zero_rules.md"),
        r#"---
name: zero-rules
mode: all
---
No permission rules here.
"#,
    )
    .unwrap();

    let capture = WarnCapture::default();
    let subscriber = tracing_subscriber::registry().with(capture.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    // thread-local subscriber 需要重建 callsite interest 缓存
    tracing::callsite::rebuild_interest_cache();

    let registry = load_agents(&[agents_dir.as_path()], &[]);

    // 加载成功，不被跳过
    assert!(registry.get("zero-rules").is_some());
    assert!(registry.get("zero-rules").unwrap().permission.is_empty());

    // 产生零规则警告
    let warnings = capture.0.lock().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("zero-rules") && w.contains("has no permission rules")),
        "expected zero-rule warning, got: {warnings:?}"
    );
}
