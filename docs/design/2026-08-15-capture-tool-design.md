# 截图工具设计（capture_game_preview）

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-tools（新工具）、visp-core（消息枚举）、visp-agent（转发）、visp-daemon（事件/WS）、visp-web（前端 handler）

## 1. 需求概述

新增一个**工具** `capture_game_preview`，供 agent（LLM）调用，截取**预览抽屉 iframe 中游戏画面**的截图，保存到会话 images 目录，返回文件路径（LLM 可用 `<image: path>` 标记读取显示）。

**已确认决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 形态 | 新增 tool（agent 可调用），非前端按钮 |
| 截图保存 | 会话 `.visp/images/` 目录（复用 uploadImage） |
| 回传 | 请求-响应（工具发信号 → 前端截图上传 → WS 回传路径） |

## 2. 架构概览

```
LLM 调用 capture_game_preview 工具
  → Tool::execute（visp-tools/src/capture.rs）
    → global_tx.send(Envelope{ CaptureGamePreview{ request_id, respond: oneshot } })
  → orchestrator 转发 → EventHub → WS → 前端
  → 前端 chat.ts handler：
      captureFrame(iframe) → dataUrl → dataURLToFile → uploadImage()
      → WS 回 capture_response{ request_id, path }
  → daemon WS handler 收到 → oneshot.send(path)
  → 工具 execute await rx（带超时）→ ToolResult::success("截图已保存: <path>")
```

## 3. 模块职责

| 模块 | 改动 |
|---|---|
| visp-tools / capture.rs | **新增** `CaptureGamePreviewTool`（name/desc/parameters/execute） |
| visp-tools / lib.rs | 导出 capture 模块 |
| visp-core / agent.rs | `AgentMessage` + `AgentEvent` 加 `CaptureGamePreview { request_id, respond }` |
| visp-agent / orchestrator.rs | `AgentMessage::CaptureGamePreview` 转发（构造 EventFrame → grpc_tx） |
| visp-daemon / event.rs | `SerializableEvent` 加 `CaptureGamePreview`（server→client）+ `CaptureResponse`（client→server） |
| visp-daemon / event_hub.rs | convert_frame 映射；提取 oneshot 存入 pending 表 |
| visp-daemon / ws/handler.rs | 收 `CaptureResponse` → oneshot 回传 |
| visp-daemon / main.rs | 注册 CaptureGamePreviewTool |
| visp-web / api/types.ts | WS 协议加 capture 事件 |
| visp-web / stores/chat.ts | handler：captureFrame → uploadImage → 回 WS |
| visp-web / utils/captureFrame.ts | **复用**（已实现） |

## 4. 核心实现

### 4.1 工具（visp-tools/src/capture.rs）

```rust
pub struct CaptureGamePreviewTool;

#[async_trait]
impl Tool for CaptureGamePreviewTool {
    fn name(&self) -> &str { "capture_game_preview" }
    fn description(&self) -> &str { "截取预览抽屉中游戏画面的截图..." }
    fn parameters(&self) -> Value { json!({ "type": "object", "properties": {} }) }
    async fn execute(&self, _args, context: &ToolContext) -> ToolResult {
        // 1. 无 global_tx → error（对齐 OpenGamePreviewTool）
        // 2. 生成 request_id（uuid）
        // 3. oneshot channel；发 Envelope{ CaptureGamePreview{ request_id, respond: tx } }
        // 4. await rx（带 10s 超时）→ Ok(path) / Err(截图失败)
    }
}
```

### 4.2 消息枚举（visp-core/agent.rs）

```rust
// AgentMessage 加：
CaptureGamePreview {
    request_id: String,
    respond: tokio::sync::oneshot::Sender<Result<String, String>>,  // 截图文件路径 or 错误
},
```

（复用 UserQuery 的 oneshot + pending 模式）

### 4.3 前端 handler（visp-web/stores/chat.ts）

```ts
case 'capture_game_preview': {
  // 需要 iframe 引用 —— 从 GamePreviewDrawer 提供（见边界）
  // 1. captureFrame(iframeRef) → dataUrl
  // 2. dataURLToFile(dataUrl, 'screenshot_<reqId>.png')
  // 3. uploadImage(sessionId, file) → { path }
  // 4. ws.send({ type: 'capture_response', request_id, path })
}
```

### 4.4 WS 协议（event.rs / types.ts）

```ts
// server → client
| { type: 'capture_game_preview'; request_id: string }
// client → server
| { type: 'capture_response'; request_id: string; path: string }
```

## 5. 关键难点与边界

| 场景 | 处理 |
|---|---|
| **抽屉未打开**（iframe 不存在） | 前端 handler 先 `setGamePreviewOpen(true)` + 等 iframe @load 再截图（参考 GamePreviewDrawer 的 focus 逻辑） |
| **iframe 引用获取** | GamePreviewDrawer 的 `iframeRef` 是局部 ref——需提升为 store 或全局可访问（如 chat store 加 `previewIframeEl`） |
| 截图超时（2s） | captureFrame 返回 `{ error: 'timeout' }` → 前端回传错误 → 工具返回失败 |
| 单 Agent 模式（global_tx: None） | 工具 error（对齐 OpenGamePreviewTool） |
| 跨域 iframe / tainted canvas | 截图桥已有 error 分支 → 回传失败 |
| 前端未连 WS / 无响应 | 工具 10s 超时 → error |
| uploadImage 20MB 上限 | 截图一般 <2MB，可接受 |

## 6. 影响范围

**新增**：`visp-tools/src/capture.rs`、`capture_tests.rs`
**修改**：agent.rs、orchestrator.rs、event.rs、event_hub.rs、ws/handler.rs、main.rs、lib.rs、types.ts、chat.ts、GamePreviewDrawer.vue（暴露 iframeRef）

## 7. 测试策略（TDD 重点）

1. **工具单测**：有 global_tx → 发 CaptureGamePreview envelope + await 回传；无 global_tx → error。
2. **orchestrator**：收到 CaptureGamePreview → 转发 EventFrame。
3. **前端 handler**：capture_game_preview 事件 → captureFrame + uploadImage + 回 capture_response（mock fetch/WS）。
4. **WS 回传**：capture_response → oneshot 送达工具。

## 8. 验证标准

- `cargo test`（visp-tools/core/agent/daemon）+ clippy + fmt。
- 前端 vitest + vue-tsc。
- 手动：agent 调用 capture_game_preview → 抽屉截图 → 返回路径 → LLM 显示图片。
