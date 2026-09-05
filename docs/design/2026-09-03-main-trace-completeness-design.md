# 主 Agent Trace 完整性设计（LLM generation span / trace 关联 / turn2 断层诊断）

> 日期：2026-09-03
> 状态：待用户审核
> 范围：visp-core（agent_loop）、visp-agent（orchestrator）、otel/langfuse 配置

## 1. 背景：三个观测断层（2026-09-01 远程生成实测）

09-01 主 agent（session `0566e4a2`，trace `87585aae`）从 08:47 运行到 09:11+，Langfuse 中只有 08:47:06–08:50:46 的数据。21 分钟活动（4 波派发、子结果收集、9.6 分钟 LLM 空隙）不可见。

| # | 断层 | 表现 |
|---|---|---|
| ① | turn 2 的 run span 完全缺失 | 主 trace 只含 turn 1（`StreamDecision::Done` 正常结束）；turn 2（08:51:22–09:11:37）连 `visp.agent.run` span 都没有。本地日志 20 次主 agent LLM 调用均有记录，说明 daemon 层不丢，嫌疑在 span 创建路径或导出层 |
| ② | 子 agent 是独立 root trace | 16 个子 trace 平铺；仅 `visp.agent.parent_session_id` 属性弱关联，Langfuse UI 无 span 树嵌套 |
| ③ | 无 LLM generation span | LLM 调用明细（耗时、token）只是 run span 的 attributes；一旦 run span 缺失（断层①），9.6 分钟空隙在 Langfuse **没有任何观测对象** |

（补充事实：子 agent trace 内部结构为 spawn span + agent.run span 成对出现，parent 链接指向的是不存在的 span id，同样是"独立 root"现象的一部分。）

## 2. 目标

1. **主 agent 每次 LLM 调用在 Langfuse 可见**（含多波派发期间的长调用）——即使 run span 缺失也有独立观测对象
2. 主-子 trace 可关联（UI 上能从主 trace 跳到子 trace）
3. 查明断层①根因并修复

## 3. 设计

### 3.1 改动 ③（优先）：LLM generation span

**位置**：`crates/visp-core/src/agent_loop.rs`，`call_llm_with_retry` 调用点外层

**行为**：

- 每次 LLM 调用包一层 span：`tracing::info_span!("visp.llm.call", ...)`
- 记录字段：
  - `gen_ai.operation.name = "chat"`、`gen_ai.request.model`
  - `gen_ai.usage.input_tokens` / `gen_ai.usage.output_tokens`（真实 usage，无则 est）
  - `visp.agent.session_id`、`visp.agent.kind`、iteration 序号
  - `langfuse.observation.type = "generation"`（沿用 run span 的字段惯例，agent_loop.rs:1546-1578）
- 耗时由 span start/end 自然表达，无需额外字段

**为什么优先**：这一步单独生效即可消灭"9.6 分钟不可见"——generation span 的 start/end 就是主 agent 等待期，无论断层①是否修复。

**开关**：复用 `langfuse_enabled` 即可（span 在 disabled 分支不创建）；span 量增长约 ×2-3，若后续存储压力大，加 `langfuse_llm_spans: bool`（默认 true）。

### 3.2 改动 ①：turn 2 run span 缺失诊断（先诊断后修）

**诊断步骤**（不改行为，只加观测）：

1. run span 创建处（agent_loop.rs:1546）之后追加 `info!` 日志：`session_id` + `visp_trace_id`（已有变量，agent_loop.rs:1604），本地日志与 Langfuse 可对账
2. 复现路径验证：同一个 session 第二次 `run_agent_loop`（turn 2）是否走了不同入口（续跑/restart 路径绕过 span 包装？）
3. 检查 OTel batch exporter 是否在长会话中丢 batch（batch timeout / queue 满）

**候选根因**（按嫌疑排序）：

| 嫌疑 | 验证方式 |
|---|---|
| turn 2 走了不创建 run span 的入口 | 诊断日志：turn 2 有无 `visp_trace_id` 打印 |
| OTel exporter 丢 batch | collector 侧 `p_timestamp` 与本地日志时间差；queue 指标 |
| run span 父上下文断裂被采样丢弃 | turn 1 与 turn 2 的 span_flags 对比（257 = recorded） |

**修复量**：根因确认前无法估计；诊断本身 ~20 行。

### 3.3 改动 ②：主-子 trace 关联

**现状**：agent_loop.rs:1604-1605 已生成 `visp.span.w3c_id`，代码注释提到 ParentLinkLayer；`Envelope.trace_context`（agent.rs）字段已存在——传播基建半成品。

**方案**（不追求 OTel 真嵌套，用属性关联）：

1. **子 → 父**：orchestrator `start_sub_agent` 时把父 trace 的 `langfuse.trace.id`（即主 trace id）与父 session id 一并通过 spawn 参数传入；子 agent run span 记录属性：
   - `visp.parent.trace_id`
   - `visp.parent.span_id`（父 spawn span 的 w3c id）
2. **父 → 子**：spawn span（`visp.subagent.spawn`）记录 `visp.child.trace_id` = 子 trace id（orchestrator 在创建子 session 时已生成，加 attribute 即可）
3. Langfuse UI 侧通过 metadata/关联字段呈现父子（Langfuse 原生支持 trace 间引用的展示依赖导出端字段命名，落地时以 `visp.parent.trace_id` 为准在 UI 检索）

**注意**：不改动 spawn 工具签名（`pending_call_id` 流转不动），只在 orchestrator 内部把已有的两边 id 写入 span 属性，风险低。

### 3.4 优先级与依赖

```
③ LLM span ──────────── 独立生效，最高优先
① 诊断 ──────────────── 独立进行；修复量待根因
② trace 关联 ────────── 独立生效；放最后（纯增强）
```

三者互不依赖，③+①诊断 可先行。

## 4. 风险

| 风险 | 缓解 |
|---|---|
| span 数量 ×2-3，Langfuse 存储/费用上升 | 默认沿用 langfuse_enabled 开关；必要时加独立开关；`langfuse_capture_max_chars` 惯例已存在 |
| ② 需要动 orchestrator 内部传参 | 只加 attribute 不改签名；orchestrator_tests 已覆盖 spawn 路径 |
| ① 根因在 collector 侧（非本仓库） | 诊断日志可定位归属；collector 配置独立于代码修复 |

## 5. 测试计划

| 用例 | 断言 |
|---|---|
| ③ 单次 LLM 调用 | 存在 `visp.llm.call` span，含 model/usage 字段，时长 ≈ 调用耗时 |
| ③ 重试路径 | 每次 attempt 一个 span（或 span 内 attempt 计数），失败 attempt 也可见 |
| ③ langfuse_enabled=false | 无 llm span，行为与现状一致 |
| ② spawn 属性 | spawn span 含 `visp.child.trace_id`；子 run span 含 `visp.parent.trace_id`/`parent_span_id` |
| ① 回归 | turn 2 复现场景修复后，Langfuse 中主 trace 覆盖全程 |

## 6. 工作量

- ③：~30 行 + 3 单测
- ①诊断：~20 行；修复：未知（根因确认后另立决策）
- ②：~80 行，跨 orchestrator/agent_loop

合计 1-1.5 天（不含①的修复）。
