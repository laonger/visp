# history 写入入口收敛重构（history commit entry refactor）

> 前置任务：`2026-12-01-usage-anchored-context-trim-design.md`（usage 锚定剪裁）依赖本重构提供的带记账入口。本重构**独立成立、先行实施、独立验收**，不包含任何剪裁行为。

## 1. 目标

把 `agent_loop.rs` 中 14 处 history 写入的内联样板收敛为两个统一入口，顺带修复两个现存缺陷（临时消息漏赋 `estimated_tokens`、push 先于落库导致 history/DB 分叉）。**纯重构，无行为变更**（除两处缺陷修复外）。

一句话：**两个入口管所有写入，落库先行，失败语义统一。**

## 2. 现状与问题

### 2.1 写入点全景（14 处 push + 1 处删除）

`ctx.history.push` 在 `agent_loop.rs` 有 14 处调用点，按性质分两类：

**业务消息（12 处，push + 落库双写）**——每处都是独立业务事件：

| 事件 | 位置 |
|---|---|
| thinking 消息（流式 / 非流式 / thinking-only 三条路径的复制粘贴拷贝） | 812、1111、1137 |
| 文本回复（两条路径的复制粘贴拷贝） | 921、1168 |
| 内容被拦截的回复 | 857 |
| assistant + tool_calls | 1293 |
| tool 结果 | 1779 |
| 用户新消息 | 1989 |
| 断流 partial 保存 | 2148 |
| 断流续传提示 | 2161 |
| USER_QUERY 回答 | 2286 |

**临时 steering 消息（2 处，只 push 不落库，刻意不持久化）**：

| 事件 | 位置 |
|---|---|
| doom-loop 警告 | 1369 |
| 截断续传通知 | 2340 |

另有 `cleanup_orphan_tool_uses`（`agent_loop.rs:1970`）对 history 做**删除**（孤儿 tool_use 清理）。

事件本身不冗余——14 处对应 ~11 种不同的消息产生时机，无法合并；**冗余在机制层**：`estimated_tokens 赋值 → push → sm.append_message → 错误处理`这套双写样板内联重复了 12 次。

### 2.2 缺陷一：临时消息漏赋 estimated_tokens

`agent_loop.rs:1369`、`:2340` 两处 `Message::system(...)` 直接 push，**未赋 `estimated_tokens`**。现状无实际影响（该字段只用于展示/估算参考），但在剪裁设计（前置文档）的计数器模型下，未赋值消息会成为记账黑户，导致 occupancy 低估 → 剪裁过晚 → 超窗。本重构统一赋值，为剪裁铺路。

### 2.3 缺陷二：push 先于落库，失败时 history/DB 分叉

现状顺序：`ctx.history.push(msg)` → `sm.append_message(msg)`；落库失败时 history 已含该消息而 DB 没有，且循环终止后内存 state 被丢弃——DB 永久缺失该消息（会话恢复后丢失）。

### 2.4 缺陷三：失败控制流三套写法并存

同一"落库失败即致命"语义三种表达：

| 写法 | 位置 |
|---|---|
| 返回 `Err(())`（Result 风格） | 812（及同构的 857、921、1111、1137、1168、1293） |
| 返回 `bool`（true = fatal） | 1779（工具执行函数内） |
| 直接 `return ()`（无返回值风格） | 1989、2161、2286 |

## 3. 设计

### 3.1 两个入口

```rust
// 业务消息：落库先行，成功后入内存
async fn commit_message(
    ctx: &mut AgentContext, sm: &SessionManager, sid: &str, tx: &EventTx,
    mut msg: Message,
) -> Result<(), CommitError>;

// 临时 steering 消息：只入内存，不落库
fn push_ephemeral(ctx: &mut AgentContext, msg: Message);
```

`commit_message()` 内部顺序：

```
1. estimated_tokens ← estimate_message_tokens(&msg)
2. sm.append_message(&msg)              // 落库先行
   失败 → 返回 Err（history 未动，两边一致）
3. ctx.history.push(msg)                // 成功后入内存
```

`push_ephemeral()` 内部顺序：

```
1. estimated_tokens ← estimate_message_tokens(&msg)   // 修复缺陷一
2. ctx.history.push(msg)
```

### 3.2 落库先行的行为等价性论证

- 现状所有落库失败路径都**终止循环**（finish_loop + return），终止后内存 history 即被丢弃，因此"失败时 history 有没有这条消息"对用户无可见差异
- UI 展示走独立的 `send_event` 流，与 history push 无关，顺序调整不影响 UI
- 唯一变化：失败时 DB 与 history **都不含**该消息（现状是 history 有、DB 没有）——这是修复而非行为变更

### 3.3 失败控制流统一

`commit_message()` 返回 `Result`，错误处理收敛在入口内部（发送 `AgentEvent::Error` + `finish_loop(Error)`），调用方只做本地控制流映射：

- Result 风格函数（812 等 7 处）：`commit_message(...).await?` 风格直接传播
- bool 风格函数（1779）：`if commit_message(...).await.is_err() { return true; }`
- `()` 风格（1989、2161、2286）：`if commit_message(...).await.is_err() { return; }`

不强行统一外层函数签名（那是更大范围的改动，收益低）；只统一"错误事件发送 + finish_loop"到入口内部，调用方保留各自的最小映射。

### 3.4 错误信息保留语境

现状各处错误文案不同（`Failed to append thinking message` / `Failed to append tool result` 等）。`commit_message()` 增加一个 `context: &str` 参数（如 `"thinking"`、`"tool result"`、`"user message"`），错误文案格式统一为 `Failed to append {context}: {e}`，语境不丢失。

### 3.5 迁移清单（验收对照表）

| 调用点 | 目标入口 | 备注 |
|---|---|---|
| 812、857、921、1111、1137、1168、1293、1779、1989、2148、2161、2286 | `commit_message()` | 12 处业务消息 |
| 1369、2340 | `push_ephemeral()` | 2 处临时消息，补赋 estimated_tokens |
| 1970 `cleanup_orphan_tool_uses` | 保持独立函数 | 删除操作，本重构不动；剪裁设计再挂记账 |

（注：thinking ×3、text ×2 的复制粘贴拷贝，其**消息构造**逻辑留在各路径原地，只收敛**提交机制**；构造逻辑的合并不在本重构范围。）

## 4. 模块划分

| 模块 | 改动 |
|---|---|
| `visp-core/src/agent_loop.rs` | 新增 `commit_message` / `push_ephemeral`；14 处写入点迁移；错误处理收敛 |
| 其他 crate | **无改动** |

## 5. 明确不做

- **不合并消息构造逻辑**：thinking/text 的多份构造拷贝是各路径的分支差异，合并属于另一层面的清理，与入口收敛解耦
- **不统一外层函数签名**：bool / Result / () 三种函数签名的全局统一收益低、波及面大，只做 §3.3 的最小映射
- **不加计数器记账**：记账是剪裁设计的事，本重构只保证"入口唯一"，让剪裁设计有干净的挂载点
- **不改 `cleanup_orphan_tool_uses`**：删除路径的记账随剪裁设计实施

## 6. 验收标准

1. `agent_loop.rs` 中 `ctx.history.push` 直接调用只剩 `commit_message` / `push_ephemeral` 两个入口内部各一处，无旁路残留（对照 §3.5 迁移清单逐项核对）
2. **无行为变更回归**：既有 `cargo test --workspace` 全部通过；落库失败时 history 与 DB 均不含该消息（新增用例：mock session manager 落库失败，断言两边一致）
3. 两处临时消息（1369、2340）的 `estimated_tokens` 非零（新增用例）
4. 错误文案统一为 `Failed to append {context}: {e}` 格式，语境词保留
5. 落库成功路径的顺序可观测：history 中消息出现于落库成功之后（新增用例：成功路径断言 push 已发生）
