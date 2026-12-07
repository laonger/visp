# 工作计划：history 写入入口收敛重构

> 设计文档：`docs/design/2026-12-06-history-commit-entry-refactor-design.md`
> 范围：仅 `crates/visp-core`（`src/agent_loop.rs` + `src/agent_loop_tests.rs`），其他 crate 无改动

## 概述

把 `agent_loop.rs` 中 14 处 history 写入（12 处业务消息 + 2 处临时 steering）收敛为 `commit_message()` / `push_ephemeral()` 两个入口，落库先行，顺带修复两个缺陷（临时消息漏赋 `estimated_tokens`、push 先于落库的分叉）。纯重构，无剪裁行为。

**单文件改动 → 全部步骤串行**（无文件级写冲突可并行）。

## 实现要点（设计文档的落地修正）

- 入口签名（基于实际代码核实）：
  ```rust
  async fn commit_message(
      ctx: &mut AgentLoopContext, sm: &SessionManager, sid: &str,
      tx: &mpsc::Sender<AgentEvent>, context: &str, mut msg: Message,
  ) -> Result<(), ()>        // 错误类型用 ()，与现有 Err(()) 风格一致（设计文档中的 CommitError 简化掉）

  fn push_ephemeral(ctx: &mut AgentLoopContext, msg: Message)
  ```
- `commit_message` 内部顺序：`estimated_tokens ← estimate_message_tokens(&msg)` → `sm.append_message(sid, msg.clone())`（**落库先行**，append 按值接收需 clone）→ 成功后 `ctx.history.push(msg)`；失败 → `send_event(AgentEvent::Error{ "Failed to append {context}: {e}" })` + `sm.finish_loop(sid, SessionStatus::Error)` → `Err(())`
- `push_ephemeral` 内部：赋 `estimated_tokens` → `ctx.history.push(msg)`，不落库
- 错误处理收敛在入口内部；调用方只保留最小控制流映射（`?` / `return true` / `return`）
- 测试设施：`SessionStore` 是 trait（`session.rs:62`），`SessionManager::new(impl SessionStore)` 可注入 `FailingSessionStore` 测试替身；`agent_loop_tests.rs` 是 agent_loop 的 `#[cfg(test)]` 子模块，可直接调用私有入口函数

## 步骤 1：入口函数落地

### 1a：🔴 测试（先写，编译失败即红）

在 `agent_loop_tests.rs` 新增单元测试，直接调用两个私有入口：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `commit_message_success_pushes_after_persist` | 落库成功：`append_message` 收到该消息、history 含该消息、`estimated_tokens` 非零 |
| 2 | `commit_message_persist_failure_leaves_both_empty` | 落库失败（FailingSessionStore）：返回 `Err`、history **不含**该消息（两边一致） |
| 3 | `commit_message_persist_failure_emits_error_event` | 落库失败：事件流收到 `AgentEvent::Error`，文案为 `Failed to append {context}: ...` 格式 |
| 4 | `push_ephemeral_assigns_estimated_tokens` | `push_ephemeral` 后消息 `estimated_tokens` 非零 |
| 5 | `push_ephemeral_does_not_persist` | `push_ephemeral` 后 store 中消息数不变（不落库） |

### 1b：🟢 实现

- 在 `agent_loop.rs` 实现 `commit_message` / `push_ephemeral`（见实现要点）
- 此时旧调用点未迁移，两个入口暂无生产调用方（`#[allow(dead_code)]` 临时标注，步骤 2-4 迁移完移除）

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings
```

#### ♻️ 重构

无（新代码）。

#### 📦 提交

`refactor(core): 新增 commit_message/push_ephemeral 统一 history 写入入口`

## 步骤 2：迁移 Result 风格调用点（7 处）

### 2a：🔴 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 既有集成测试全绿（回归） | `test_actual_tokens_persisted_on_assistant_message` 等 192 个既有用例不改断言通过 |

### 2b：🟢 实现

迁移 7 处（`agent_loop.rs` 812、857、921、1111、1137、1168、1293——thinking ×3、拦截回复、text ×2、assistant+tool_calls）：

- 删除各处内联的 `estimated_tokens` 赋值 + `history.push` + `append_message` + 错误处理样板
- 替换为 `commit_message(ctx, &sm, sid, tx, "thinking"|"assistant"|"assistant blocked", msg).await?`
- 移除步骤 1 的 `#[allow(dead_code)]`（部分）

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings
```

#### 📦 提交

`refactor(core): 迁移 Result 风格落库调用点到 commit_message`

## 步骤 3：迁移 bool / () 风格调用点（5 处）

### 3a：🔴 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `user_message_persist_failure_terminates_loop_cleanly` | 集成测试：FailingSessionStore 注入失败 → `run_agent_loop` 正常返回、会话状态为 Error、store 与 history 均不含该消息（覆盖 1989 路径的落库先行语义） |
| 2 | 既有集成测试全绿（回归） | 含 tool 结果路径（1779 迁移后 bool 语义不变） |

### 3b：🟢 实现

- 1779（tool 结果，bool 风格）：`if commit_message(...).await.is_err() { return true; }`
- 1989（用户新消息）、2148（断流 partial）、2161（续传提示）、2286（USER_QUERY 回答）（`()` 风格）：`if commit_message(...).await.is_err() { return; }`
- 移除剩余 `#[allow(dead_code)]`

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings
```

#### 📦 提交

`refactor(core): 迁移 bool/() 风格调用点，落库先行`

## 步骤 4：迁移临时 steering 消息（2 处，缺陷修复）

### 4a：🔴 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 既有集成测试全绿（回归） | 步骤 1 的 `push_ephemeral` 单元测试已覆盖赋值语义，此处验证迁移后调用点行为 |

> doom-loop（1369）与截断续传（2340）触发条件苛刻（连续 thinking-only 上限 / mid-stream 断流），不为迁移本身搭集成场景；入口语义已由步骤 1 单元测试保证。

### 4b：🟢 实现

- 1369（doom-loop 警告）、2340（截断续传通知）改为 `push_ephemeral(ctx, msg)`——**补赋 `estimated_tokens`（缺陷一修复）**

#### 🧪 测试 → 🔍 类型检查

```bash
cargo test -p visp-core && cargo clippy -p visp-core -- -D warnings
```

#### 📦 提交

`fix(core): 临时 steering 消息补赋 estimated_tokens 并迁移到 push_ephemeral`

## 步骤 5：验收（设计 §6 对照，无独立提交）

| # | 验收项 | 命令/方法 |
|---|---|---|
| 1 | 无旁路 push 残留 | `grep -n "ctx.history.push" crates/visp-core/src/agent_loop.rs` 仅剩两入口内部各一处 |
| 2 | 全 workspace 门禁 | `cargo build --workspace && cargo clippy --workspace -- -D warnings && cargo fmt -- --check && cargo test --workspace` |
| 3 | 迁移清单逐项核对 | 对照设计 §3.5 表格：12 处 → `commit_message`、2 处 → `push_ephemeral` |
| 4 | 错误文案统一 | grep 确认 `Failed to append {context}` 格式，语境词（thinking / tool result / user message 等）保留 |

## Wave 并行策略

单文件改动，**全部串行**：

```
Wave 1: 步骤 1（入口 + 单元测试）
Wave 2: 步骤 2 → 步骤 3 → 步骤 4（迁移批次，同文件串行）
Wave 3: 步骤 5（验收）
```

## 依赖关系总览

```
步骤1 (入口函数)
  └─→ 步骤2 (Result 风格 7 处)
        └─→ 步骤3 (bool/() 风格 5 处)
              └─→ 步骤4 (ephemeral 2 处)
                    └─→ 步骤5 (验收)
```

## 测试覆盖汇总

| 步骤 | 模块 | 新增用例 | 回归 |
|---|---|---|---|
| 1 | visp-core（单元） | 5 个（入口语义：成功/失败/事件/赋值/不落库） | — |
| 2 | visp-core（集成） | 0 | 192 个既有用例 |
| 3 | visp-core（集成） | 1 个（落库失败干净终止 + 两边一致） | 既有用例 |
| 4 | visp-core（集成） | 0（入口已覆盖） | 既有用例 |
| 5 | — | 验收 grep + 全 workspace 门禁 | — |

## 备注

- **已知限制**：doom-loop / 截断续传两条路径不为迁移搭集成场景（触发条件苛刻），依赖入口单元测试 + 既有回归；后续如需可补
- **设计偏差**：错误类型从设计文档的 `CommitError` 简化为 `()`（与现有 `Err(())` 风格一致，无信息损失）
- **不做**（设计 §5）：不合并消息构造逻辑、不统一外层函数签名、不加计数器记账（剪裁设计的事）、不动 `cleanup_orphan_tool_uses`
- 每步一个 commit，可独立回滚；步骤 1 的临时 `#[allow(dead_code)]` 在步骤 2/3 分批移除
