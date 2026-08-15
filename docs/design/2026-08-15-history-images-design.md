# 历史会话图片恢复设计

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-daemon（DTO）、visp-web（loadHistory）

## 1. 需求概述

修复历史会话恢复时**图片不显示**：

1. **远程 URL 图片**（AI 生成，content 里的 `<image: | url>` 标记）——当前可显示，保持。
2. **用户上传图片**（存于消息 `images_json` 字段，本地路径）——当前恢复时**完全丢失**，需修复。

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 图片类型 | 两种都需显示（远程 + 本地上传） |
| 问题表现 | 恢复后看不到 |

## 2. 根因

| 层 | 问题 |
|---|---|
| 后端 DTO | `MessageDto` **无 `images_json` 字段**，`message_to_dto` 不序列化消息的图片字段 |
| 前端 loadHistory | 只解析 content 里的 `<image: >` 标记，**不解析 `images_json`** |

用户上传图片存储：`message.images_json`（JSON 数组 `[{"path": "...", "base64": "..."}]`），恢复时前端拿不到 → 图片丢失。

## 3. 架构概览

```
历史消息 (DB message.images_json)
  → message_to_dto 加 images_json 字段 → MessageDto.images_json
  → 前端 fetchSessionMessages 收到
  → loadHistory 解析 images_json → push 多条 image 消息
  → ImageBlock 渲染（本地 path 走 /api/sessions/:id/images/:filename）
```

## 4. 模块职责

| 模块 | 改动 |
|---|---|
| visp-daemon / dto.rs | `MessageDto` 加 `images_json: Option<String>` |
| visp-daemon / sessions.rs | `message_to_dto` 序列化 `msg.images_json` |
| visp-web / chat.ts | loadHistory 解析 `images_json` 生成 image 消息 |

## 5. 实现细节

### 5.1 后端 DTO（dto.rs + sessions.rs）

```rust
// dto.rs MessageDto 加字段
pub images_json: Option<String>,
```

`message_to_dto`：
```rust
images_json: msg.images_json.clone(),
```
（`visp_core::message::Message` 已有 `images_json: Option<Vec<ImageBlock>>` 或 `Option<String>`——按实际字段类型处理，参考 visp-core/src/message.rs）

### 5.2 前端 loadHistory（chat.ts）

`loadHistory` 处理每个消息时，若 `m.images_json` 存在：
```ts
// MessageDto 加 imagesJson?: string
if (m.imagesJson) {
  try {
    const images = JSON.parse(m.imagesJson) as Array<{ path: string; mimeType?: string }>
    for (const img of images) {
      this.messages.push({
        id: nextMessageId++, type: 'image',
        content: '',
        imagePath: img.path,
        imageMimeType: img.mimeType,
        fromUser: type === 'user',
        timestamp: Date.now(),
      })
    }
  } catch { /* 解析失败忽略 */ }
}
```

### 5.3 ImageBlock 渲染

复用现有逻辑：本地 path → `imageSrc` 提取 filename → `/api/sessions/:id/images/:filename`（ImageBlock 已实现，无需改）。

## 6. 边界情况

| 场景 | 处理 |
|---|---|
| images_json 为空/不存在 | 跳过（无图片消息） |
| images_json 解析失败（非法 JSON） | catch 忽略 |
| 图片文件已删除 | ImageBlock 的 src 404 → 显示裂图（现状，可接受） |
| 同一消息有 content 标记 + images_json | 两者都处理（content 拆标记 + images_json 拆图片） |
| 用户图片在 user 消息 | `fromUser: true`（右侧显示） |

## 7. 影响范围

| 文件 | 改动 |
|---|---|
| `crates/visp-daemon/src/http/dto.rs` | MessageDto 加字段 |
| `crates/visp-daemon/src/http/routes/sessions.rs` | message_to_dto 序列化 |
| `visp-web/src/api/types.ts` | MessageDto 加 imagesJson |
| `visp-web/src/stores/chat.ts` | loadHistory 解析 images_json |
| 测试 | 后端 DTO 序列化测试；前端 loadHistory images 测试 |

## 8. 测试策略（TDD 重点）

1. **后端**：message_to_dto 对含 images_json 的消息 → DTO 含该字段；无则 None。
2. **前端 loadHistory**：消息含 imagesJson → push 对应 image 消息（path/mimeType/fromUser 正确）；空/非法 → 跳过。

## 9. 验证标准

- `cargo test`（visp-daemon）+ `cargo clippy -D warnings` + `cargo fmt --check`。
- 前端新增测试通过；`vitest run` 无回归；`vue-tsc --noEmit` 0 错误。
- 手动验证：恢复含用户上传图片的会话（如 40232ebb），本地图片正常显示。
