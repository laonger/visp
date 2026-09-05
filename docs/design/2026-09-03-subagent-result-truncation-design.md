# 主 Agent 上下文精简设计（子 agent 结果回流截断）

> 日期：2026-09-03
> 状态：待用户审核
> 范围：visp-agent（orchestrator / extract_result）、visp-core（AgentConfig）、visp-config、visp-daemon（接线）

## 1. 背景与问题

### 1.1 现状链路（2026-09-01/09-02 生成任务实测）

1. 子 agent 完成 → `extract_result`（`crates/visp-agent/src/orchestrator.rs:1208`）取该子 agent 会话**最后一条 assistant 消息全文，零截断**
2. 作为 tool result 写入主 agent history（`crates/visp-core/src/agent_loop.rs:1455`，`Message::tool_with_duration`）
3. 主 agent 下一次 LLM 调用的输入 = history 全量

### 1.2 为什么 trimmer 没有兜底

`DefaultContextTrimmer`（`crates/visp-context/src/lib.rs:15`）的行为：`total_tokens <= budget` 时**原样返回整个 history**。主 agent 的 est ~34K token 远小于 max_context，因此 trimmer 从不介入——子结果全量进入 prompt。

### 1.3 实测影响

| 日期 | 现象 |
|---|---|
| 09-02 本地 | 主 agent 在 4 波派发后，LLM 调用输入 est ~34K，单次调用耗时从 ~2.5s 恶化到 34~71s |
| 09-01 远程 | 收尾 fixer 累积输入 122 万 token；主 agent 携带大结果的一次调用空转 9.6 分钟（百炼侧 prefill/排队慢） |

输入越大，上游调度越慢，且 cache 难命中。慢的根因在百炼，但**可控变量是主 agent 的输入大小**。

### 1.4 回流通道核实（2026-09-03 全量复查）

对"子 agent ↔ 主 agent"的内容通道做了全量复查，结论：**进入主 agent LLM context 的子 agent 内容，唯一来源是 `extract_result` 返回的字符串**。因此在 extract_result 单点做截断即可覆盖 100% 的回流，不存在第二条需要分别控制的内容通道。

**正向（父 → 子）**：spawn 只携带 `prompt`（orchestrator.rs:857-876 构造单条 user 消息），父 history 不带入子会话。额外附带的只有图片 fallback（10a：prompt 内 `<image:>` 标记解析；10b：继承父会话最近一条带图消息的 images），影响子 agent 输入成本，不影响回流。

**反向（子 → 父，唯一活跃通道）**：oneshot —— `AgentTool::execute`（visp-core/src/agent.rs:268）创建 `response_tx` → `handle_done`（orchestrator.rs:1046-1050）→ `extract_result` → `ToolResult::success(content)` → 主 loop 以 `Message::tool_with_duration` 写入 history（agent_loop.rs:1457）。

**已排除的非回流通道**：

| 通道 | 结论 |
|---|---|
| 子 agent 事件转发（TextDelta / ToolCallResult / UsageInfo） | 仅经 grpc_tx 送 CLI 显示（转发任务带子 session 身份，orchestrator.rs:919-945），不进父 history |
| `SubAgentComplete` inbox 路径（orchestrator.rs:1061） | 死路径：AgentTool 恒有 response_tx（handle_done 先走 oneshot 分支即 return）；子 agent 的 inbox receiver 以 `_inbox_rx` 创建即丢弃；主 loop 不阻塞在 inbox（agent_loop.rs:4881 注释） |
| tool message 元数据（duration_ms / actual_tokens_*） | 仅存 DB / 供显示；openai.rs:288 的 Tool 序列化只发 content |
| final message 的 extra_blocks（thinking blocks） | 不回流：extract_result 只取 `msg.content` |
| `<image:>` 标记 | 作为文本留在 result 内；主 loop 扫描后发 ImageBlock 事件（agent_loop.rs:1473 起，仅显示）；标记文本本身属于 result 的一部分，受 3.4 保护 |

**复查发现的边界缺陷**（本设计顺手修复，见 3.1）：`extract_result` 取"最后一条非空 assistant 消息"时不区分 `kind` —— `Message::thinking` 的 role 也是 `Assistant`（message.rs:261）。若子 agent 最后一轮只产出 thinking 无正文，推理文本会被当成 result 回流给主 agent。

## 2. 目标

- 子 agent 结果进入主 agent context 前有硬上限，主 agent LLM 输入增量可控
- 不丢失子 agent 的**结论**（通常在最终消息的尾部/摘要处）
- 可配置、可回退（默认开启，0 = 旧行为逃生门）

## 3. 设计

### 3.1 改动 A（核心）：`extract_result` 预算截断

**位置**：`crates/visp-agent/src/orchestrator.rs:1208` `extract_result`

**行为**：

- 取结果时过滤 `kind == MessageType::Thinking` 的消息（1.4 节边界缺陷：thinking 的 role 也是 Assistant，纯 thinking 尾轮会把推理文本当 result 回流）——只认 `MessageType::Text` 与含正文的 ToolCall 消息
- 结果长度 ≤ `subagent_result_max_chars`：原样返回
- 超限：保留 **头 2500 chars + 尾 1200 chars**，中间插入
  `\n...[omitted N chars by visp]...\n`
- 头部追加一行结构化元信息：
  `[subagent:fixer duration=32.5s chars=11800→4000]`
  （让主 agent 知道结果被压缩过，需要细节时可在后续对话中让子 agent 补充）
- 尾部保留 > 头部：子 agent 最终消息的结尾通常是结论、改动文件清单、遗留问题

duration 数据源：`ActiveAgent.started_at: Instant`（spawn 时注册，orchestrator.rs:793），`handle_done` 中 `started_at.elapsed()` 即得，无需额外埋点。

**伪代码**：

```rust
fn extract_result(&self, session_id: &str) -> String {
    let raw = /* 现有逻辑：最后一条非空 assistant 消息 */;
    let max = self.agent_config.subagent_result_max_chars;
    if max == 0 || raw.chars().count() <= max {
        return raw;
    }
    let (head_len, tail_len) = (2_500, 1_200.min(max - 2_500 - 32));
    format!(
        "[subagent:{name} duration={dur:.1}s chars={raw_len}->{max}]\n\
         {head}\n...[omitted {omit} chars by visp]...\n{tail}",
        ...
    )
}
```

注意按 **char_boundary** 切（现有代码多处有 char-boundary 截断惯例，如 agent_loop.rs:1641-1646）。

### 3.2 改动 B（配套）：结果自包含契约（prompt 层）

在子 agent 系统提示模板中追加一段**结果自包含契约**：

> 你的最终回复是父 agent 能看到的**唯一内容**——父 agent 看不到你的中间过程（工具调用、读过的文件、中间消息）。最终回复必须自包含：结论、改动/检查了哪些文件、遗留风险或建议，不引用"如上所述 / 前面提到 / 上文的 diff"等指代。先写 3-5 行结论（`## Summary`），再放必要的细节。

- 这不只是"输出格式约定"，而是与"只回传 result"的架构事实配套的**契约**：`extract_result` 取最后一条 assistant 消息，若该消息含悬空指代，主 agent 拿到的报告就有缺口
- 同时直接服务于截断：自包含的报告通常天然紧凑，且结论前置保证截断 head 部分信息完整
- 纯 prompt 改动，零代码风险
- 与 A 叠加生效：截断时结论前置在 head 中，永不丢失
- 位置：子 agent 系统提示的生成处（orchestrator `spawn_sub_agent` 组装 merged_rules / system prompt 处），追加一段固定指引

### 3.3 配置

| 层 | 字段 |
|---|---|
| `visp-config` AgentSection | `subagent_result_max_chars`（`#[serde(default = "default_subagent_result_max_chars")]`，默认 4000） |
| `visp-core` AgentConfig | 同名字段，daemon 接线时传入 orchestrator |
| 语义 | `0` = 不截断（保持旧行为）；`< 3000`（头+尾+开销的最小合理值）按 3000 处理并在 warn 日志中说明 |

### 3.4 图片标记保护

子 agent（vision/painter）结果可能含 `<image: ...>` 标记。截断可能把标记切碎。截断完成后调用现有的 `Message::extract_images` 解析路径做一次校验：若发现残缺标记（有开无合），将残缺段替换为 `[image marker dropped by truncation]`。图片数据本身不经过 text 截断（`msg.images` 是独立字段，不受影响）。

## 4. 不做什么

- **不改 trimmer 的"未超预算不截"行为**：影响所有 agent 的所有 tool result，波及面大；本设计已把增量掐死在源头
- **不做 LLM 摘要回流**（小模型总结子结果）：多一次 LLM 调用，把慢点换位置，与目标相悖
- **不区分 agent 类型设不同上限**：v1 统一 4000；后续按 agent name 分级是低成本扩展

## 5. 风险与缓解

| 风险 | 缓解 |
|---|---|
| fixer 报告关键 diff 被切，主 agent 误判完成 | 4000 chars 对结论部分足够；改动 B 保证结论前置；头部元信息提示"已压缩"，主 agent 可追问 |
| vision/painter 的 `<image:...>` 标记被切坏 | 3.4 的残缺标记清理 |
| 主 agent 依赖细节做下一步决策（如冲突检查）时信息不足 | 元信息含 `chars=11800→4000`，主 agent 知道有省略；可派发补充任务 |
| 配置误设 0 导致回归 | 语义上 0 = 显式旧行为，文档注明；默认 4000 |

## 6. 测试计划

| 用例 | 断言 |
|---|---|
| 短结果（< max） | 原样返回，无元信息头 |
| 长结果（> max） | 长度 = 头+尾+开销；含 `[subagent:` 头与 `[omitted ... chars]`；首尾为原文的头/尾 |
| 多字节字符边界 | 中文结果截断不 panic、不产生非法 UTF-8 |
| max = 0 | 原样返回 |
| `<image:...>` 恰在切点 | 残缺标记被替换为占位文本 |
| 纯 thinking 尾轮 | thinking 消息被过滤，回退取上一条 Text 消息（1.4 缺陷回归用例） |
| 配置接线 | daemon.toml 值传入 AgentConfig 并被 orchestrator 使用 |

## 7. 工作量

- 改动 A：~40 行实现 + 6 个单测
- 改动 B：提示模板 ~10 行
- 配置三层接线：~20 行

合计半天内。可与方案 3 的 LLM generation span 并行（不同文件：orchestrator.rs vs agent_loop.rs）。
