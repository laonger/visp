# visp 工作计划：上下文剪裁（Context Pruning）V1

> 设计文档：`docs/design/2026-12-10-context-pruning-design.md`（锚定 commit `ae456e6`）
> 前置迁移（旁路消息收敛至 commit_message/push_ephemeral）已完成于 `ae456e6`，本计划不再包含。

## 概述

实现基于索引的上下文剪裁：工具结果建索引 → 三策略评估（Duplicate / Superseded / Stale）→ 达到触发条件时原地替换占位符，替代现有三段式轮次丢弃；配套 usage 锚点占用账本、`LlmError::ContextOverflow` 最后防线、配置节与 daemon 装配。

**涉及包**：visp-core（类型/账本/事件/兜底）、visp-context（索引/策略/调度）、visp-llm（错误分类）、visp-config（配置节）、visp-daemon（装配）、visp-db（tool_name 落库）。

**待确认决策点**（设计 §12）按设计倾向执行：D1 bash 只失效查询类；D2 索引不持久化；D3 target_ratio 仅观测；D4 Message 新增 `message_id` + `tool_name` 两字段。

**关键代码事实**（已核实）：
- `agent_loop.rs` 位于 **visp-core**（2372 行）；`commit_message:178`、`push_ephemeral:211`、工具结果处理点 `execute_tool_calls:1180`（结果处理 1688-1690）、usage 流收集 `:632`、trim 调用 `:332`（PromptBuilder::build）
- `ContextTrimmer` trait：`visp-core/src/context.rs:14`；`NoopTrimmer` 同文件
- `DefaultContextTrimmer`（三段式轮次丢弃）：`visp-context/src/lib.rs`（360 行，`drop_old_turns:183`、`keep_head_and_tail:228`、测试在 `src/tests.rs`）
- daemon 装配：`visp-daemon/src/main.rs:322-326`；`prompt_snapshot.rs` 已引用 trimmer
- `LlmError`：`visp-core/src/error.rs:27`
- `Message`：`visp-core/src/message.rs:59`（已有 `estimated_tokens`/`skip_context`/`tool_calls`/`tool_call_id`）
- visp-config 主体在 `src/config.rs`（5146 行），无 Pruning 节

---

## 步骤 1：基础类型与接口演进（visp-core / visp-llm）

### 1a：ContextTrimmer trait 结构化入参

#### 🔴 红 — 测试
现有测试迁移到新签名（行为断言不变）：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 现有 trim 测试迁移 | context_tests.rs / visp-context tests.rs 全部改用 `TrimContext` 入参，断言不变 |
| 2 | 锚点入参透传 | 传入 anchor/pending 的 mock trimmer 能读到结构化字段 |
| 3 | system_tokens 入参 | trimmer 收到独立 system token 数（不再从 system_overhead 混算） |

#### 🟢 绿 — 实现
- `context.rs` 新增 `TrimContext<'a>`（history、anchor_prompt_tokens: Option\<u32\>、pending_append_tokens: i64、system_tokens: u32、max_context_tokens: u32、output_reserve: u32），`trim(&self, TrimContext) -> Vec<Message>`
- 适配全部实现与调用点：`NoopTrimmer`、`DefaultContextTrimmer`（行为暂不变）、`agent_loop.rs:332`、`daemon/main.rs:323`、`prompt_snapshot.rs`

#### 🧪 测试
`cargo test -p visp-core -p visp-context -p visp-daemon && cargo clippy --workspace -- -D warnings`

#### 📦 提交
`refactor(core): ContextTrimmer trait 演进为结构化 TrimContext 入参`

### 1b：Message 新增字段 + tool_name 落库

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 构造默认值 | 各构造函数 message_id=0、tool_name=None |
| 2 | tool_name 落库往返 | sqlite store 保存/读回 tool 结果消息，tool_name 列不再为空 |
| 3 | 旧数据兼容 | 读回无 tool_name 的历史行 → None，不报错 |

#### 🟢 绿 — 实现
- `message.rs`：`message_id: u64`、`tool_name: Option<String>`，构造函数补默认值
- visp-db 序列化/反序列化补 tool_name 列读写

#### 🧪 测试
`cargo test -p visp-core -p visp-db`

#### 📦 提交
`feat(core): Message 新增 message_id 与 tool_name 字段，修复 tool 结果落库 tool_name 为空`

### 1c：LlmError::ContextOverflow 与 classify_api_error

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | Anthropic 文案 | "prompt is too long" → ContextOverflow |
| 2 | OpenAI 系文案 | "maximum context length" / "context_length_exceeded" → ContextOverflow |
| 3 | 宽松兜底 | "context length" / "too many tokens" → ContextOverflow |
| 4 | 非超限错误 | 401/429/普通 500 → 各自原变体，不误判 |
| 5 | provider 出口 | 三个 provider 的 Api 错误出口统一经过 classify |

#### 🟢 绿 — 实现
- `error.rs:27` 新增 `ContextOverflow` 变体
- visp-llm 新增 `classify_api_error` 共享判定；三个 provider 的 Api 错误出口统一走它
- agent_loop 本步不改（匹配变体在 6d）

#### 🧪 测试
`cargo test -p visp-llm -p visp-core`

#### 📦 提交
`feat(llm): 新增 LlmError::ContextOverflow 与 classify_api_error 共享判定`

---

## 步骤 2：占用账本与消息标识（visp-core::agent_loop）

### 2a：锚点账本（real_prompt_tokens + pending_append_tokens）

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | commit_message 记账 | 消息入 history 后 pending += estimated_tokens |
| 2 | push_ephemeral 记账 | ephemeral 消息同样累加 |
| 3 | usage 有效更新锚点 | 流正常结束、input+cache_read+cache_creation>0 → anchor=R、pending=0 |
| 4 | usage 全 0 不更新 | 锚点与计数器保持不动 |
| 5 | 流中断/请求失败不更新 | 锚点保持旧值 |
| 6 | 模型切换清零 | anchor=None、pending=0 |
| 7 | 不变量 | anchor + pending == 若现在发送的总量估计 |

#### 🟢 绿 — 实现
- `AgentLoopContext` 新增两字段（运行态，不持久化）
- 记账挂在 `commit_message:178` / `push_ephemeral:211`（history 唯二入口）
- usage 更新放在流正常结束后（`:632` 收集处之后的流收尾点）
- 模型切换点清零（定位 service / start_loop 的模型切换路径）

#### 🧪 测试
`cargo test -p visp-core`

#### 📦 提交
`feat(core): agent loop 占用账本（usage 锚点 + 追加量计数器）`

### 2b：message_id 分配与 tool_name 补充

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 分配递增 | 同一 loop 内 commit_message 分配的 message_id 单调递增 |
| 2 | tool 结果带 tool_name | 工具结果处理点（:1688-1690）构造的消息带 tool_name |
| 3 | 现有 commit_message 测试回归 | 6135-6216 行现有测试全部通过 |

#### 🟢 绿 — 实现
- loop 内自增计数器，`commit_message` 分配
- 工具结果消息补 `tool_name`

#### 🧪 测试
`cargo test -p visp-core`

#### 📦 提交
`feat(core): commit_message 分配 message_id，工具结果消息补充 tool_name`

---

## 步骤 3：ContextIndex（visp-context::index，新模块）

### 3a：核心类型与索引结构

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 新建条目 | ToolCompleted → 主表新增，状态 Active |
| 2 | 路径条目表 | 同路径多条目可批量查出 |
| 3 | 指纹命中 | 同 fingerprint 查到已有 entry_id |
| 4 | 并发 | Arc\<RwLock\> 多线程读写无数据竞争（基本 smoke） |
| 5 | 条目↔消息关联 | entry_id ↔ message_id 关联可双向查 |

#### 🟢 绿 — 实现
`ContextEntry`（状态机 Active/Superseded/Stale/Pruned、ResourceRef、created_revision、fingerprint、estimated_saved_tokens 预留）、`ContextIndex`（主表/路径版本表/路径条目表/指纹表，RwLock）、`ContextEvent` 枚举、revision 计数器。

#### 🧪 测试
`cargo test -p visp-context`

#### 📦 提交
`feat(context): ContextIndex 索引核心类型与事件模型`

### 3b：事件处理与参数提取

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | write/edit 失效 | FileWritten → 该路径所有读取条目 Stale、版本失效、revision+1 |
| 2 | bash 失效范围 | WorkspaceChanged → 查询类条目 Stale，**文件读取条目不标**（D1） |
| 3 | 指纹查重建条目 | 同 revision 同指纹 → 旧条目 Superseded、superseded_by 指向新条目 |
| 4 | 跨 revision 不去重 | 不同 revision 相同指纹 → 旧条目不动 |
| 5 | 参数解析失败降级 | JSON 解析失败 → 降级为不可剪裁 CommandOutput（无 ResourceRef/指纹） |
| 6 | 读取类记版本 | read 条目记录内容 hash 与行范围 |
| 7 | 只读不递增 | read/grep/glob/fetch 完成 → revision 不变 |

#### 🟢 绿 — 实现
事件处理逻辑（按 §4.3/§4.4 规则）+ visp-context 侧工具参数字段提取（path/query/command，按工具名分支）。

#### 🧪 测试
`cargo test -p visp-context`

#### 📦 提交
`feat(context): 索引事件处理（revision 规则、指纹查重、参数提取降级）`

### 3c：会话恢复重建

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 从 history 重建 | tool 结果消息 + assistant tool_calls 反解 → 条目重建 |
| 2 | 恢复后首轮不标 Stale | 全部条目 created_revision=0、current_revision=0 |
| 3 | 反解失败降级 | 参数反解失败的条目不可剪裁，其余正常 |
| 4 | Pruned 不持久化 | 重建后条目回到 Active |

#### 🟢 绿 — 实现
`ContextIndex::rebuild(history)`：遍历历史重建条目，版本 hash 从存储内容重算。

#### 🧪 测试
`cargo test -p visp-context`

#### 📦 提交
`feat(context): 会话恢复时索引重建（保守初始化）`

---

## 步骤 4：剪裁策略（visp-context::pruning，新模块）

### 4a：PruningStrategy trait 与引擎

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 多策略去重 | 同一 entry 被多策略命中 → 取最高 priority 与对应 reason |
| 2 | 排序 | 候选按 priority 降序 |
| 3 | 保护规则过滤 | 最近 8 条工具条目被过滤出候选池 |
| 4 | 空索引 | 无条目 → 空计划 |

#### 🟢 绿 — 实现
`PruningStrategy` trait（输入 ContextSnapshot → 输出候选）、引擎汇总/去重/排序/保护规则（keep_recent_tool_calls=8、pinned 恒 false 预留）、`PruningPlan`。

#### 🧪 测试
`cargo test -p visp-context`

#### 📦 提交
`feat(context): 剪裁策略 trait 与引擎（保护规则、优先级汇总）`

### 4b：Duplicate 策略（priority 100）

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 同 revision 同输出 | SearchResult/DirectoryListing/CommandOutput 重复 → 候选 |
| 2 | 跨 revision 不剪 | revision 已变的相同输出不是 Duplicate |

#### 🟢 绿 — 实现
指纹表驱动（事件侧已标 Superseded，策略侧汇总为候选）。

#### 📦 提交
`feat(context): Duplicate 剪裁策略`

### 4c：Superseded 策略（priority 95）

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 完整覆盖 | 1–300 覆盖 1–100 与 1–200（同版本）→ 旧条目候选 |
| 2 | 部分重叠不覆盖 | 1–100 与 80–200 → 不候选 |
| 3 | 全文件覆盖部分 | 无行范围读取覆盖同版本一切部分读取 |
| 4 | 跨版本不覆盖 | 版本不同 → 不候选 |
| 5 | git 自我替代 | 同参数新调用 + revision 更新 → 旧条目候选（非 Stale） |
| 6 | grep/glob 不同参数 | 只能 Stale，不能 Superseded |

#### 🟢 绿 — 实现
范围覆盖判定（a）+ git status/diff 自我替代（b）。

#### 📦 提交
`feat(context): Superseded 剪裁策略（范围覆盖 + git 自我替代）`

### 4d：Stale 策略（priority 90/80）与收益估算

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 文件读取过期 | last_write_revision > created_revision → 候选（90） |
| 2 | 查询类过期 | current_revision > created_revision → 候选（80） |
| 3 | 收益口径 | 50KB 结果按 prompt 口径（8000 字符截断后 ≈2000 token）计算 estimated_saved_tokens，而非原始尺寸 |

#### 🟢 绿 — 实现
Stale 汇总 + `estimated_saved_tokens = for_prompt(原) − for_prompt(占位符)`。

#### 📦 提交
`feat(context): Stale 剪裁策略与 prompt 口径收益估算`

---

## 步骤 5：PruningTrimmer 调度与 base trimmer 退化（visp-context）

### 5a：PruningTrimmer::trim 流程

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 锚点口径占用 | occupied = anchor + pending；< 60% 预算线 → 不剪，直接委托 base |
| 2 | 估算回退口径 | 锚点缺失 → occupied = system_tokens + Σ for_prompt(history) |
| 3 | 回收不足不剪 | total_reclaim < 4096 → 委托 base |
| 4 | 达标剪裁 | 正确原地替换占位符；role/tool_call_id/条数/顺序不变 |
| 5 | 占位符文案 | 按 reason 区分且携带恢复线索（路径/提示重跑） |
| 6 | 记账同步 | 替换后消息 estimated_tokens ← 占位符尺寸；pending 扣减尺寸差 |
| 7 | 索引同步 | 剪裁条目标 Pruned；base 物理删除的消息条目同步移除 |
| 8 | assistant tool_calls 不动 | 配对另一半保留 |
| 9 | enabled=false 等价路径 | （装配侧验证，此处 mock 参数关闭策略 → 空计划） |
| 10 | 剪后委托截断 | 替换后的 history 再经 base 截断（8000 字符） |

#### 🟢 绿 — 实现
`PruningTrimmer::new(base, index, params)` 实现 `ContextTrimmer`：§5.4 七步流程；`PruningParams` 由 daemon 传参（visp-context 不依赖 visp-config）；占位符文案表。

#### 🧪 测试
`cargo test -p visp-context`

#### 📦 提交
`feat(context): PruningTrimmer 调度执行（触发判断、原地替换、账本同步）`

### 5b：base trimmer 退化（废弃轮次丢弃）

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 仅截断 | DefaultContextTrimmer 只做工具输出 8000 字符截断，不再删整轮 |
| 2 | 旧测试移除 | drop_old_turns / HEAD / TAIL / keep_head_and_tail 相关测试删除，不迁移（验收标准 6） |
| 3 | 截断回归 | 现有截断行为测试（tool_output_max_chars）保持通过 |

#### 🟢 绿 — 实现
`visp-context/src/lib.rs` 移除三段式逻辑与 `drop_old_turns:183` / `keep_head_and_tail:228`；`PruningParams` 定义放本 crate 并加 `mod pruning` / `mod index` 声明。

#### 🧪 测试
`cargo test -p visp-context && cargo clippy --workspace -- -D warnings`

#### 📦 提交
`refactor(context): 废弃三段式轮次丢弃，base trimmer 退化为仅工具输出截断`

---

## 步骤 6：配置与装配（visp-config / visp-daemon）

### 6a：PruningSection 配置节

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 默认值 | 无配置节 → enabled=true、0.60/0.40/4096/8、三策略全开 |
| 2 | 覆盖 | daemon.toml 显式配置生效 |
| 3 | 非法值 | 负数/超范围 → 加载报错或按默认（与现有 config 风格一致） |

#### 🟢 绿 — 实现
`config.rs` 新增 PruningSection；`docs/daemon.example.toml` 同步。

#### 📦 提交
`feat(config): pruning 配置节（visp-config 真源 + 示例同步）`

### 6b：daemon 装配与 start_loop 注入

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | enabled=true 装配 | start_loop 构造 PruningTrimmer（base=仅截断 trimmer + 索引句柄）注入 AgentLoopContext |
| 2 | enabled=false 零开销 | 不创建索引、不更新事件，直接注入 base trimmer |
| 3 | system tokens 快照注入 | 快照存在 → 真实 tokens；缺失/探测失败 → 本地估算回退 |
| 4 | 会话恢复触发重建 | start_loop 从 store 读回 history 后调用 index::rebuild |

#### 🟢 绿 — 实现
- `main.rs:322` 装配改造：base trimmer（仅截断）+ PruningParams（config → params 转换）
- `session.rs:350 start_loop`：构造 PruningTrimmer、重建索引、注入 context
- system token 快照查询注入（daemon 侧构建 agent loop 配置时查快照）

#### 🧪 测试
`cargo test -p visp-daemon -p visp-core`

#### 📦 提交
`feat(daemon): PruningTrimmer 装配、start_loop 注入与 system token 快照接入`

### 6c：agent_loop 事件接入点

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | ToolCompleted 发射 | 工具结果处理点（:1688-1690）按工具类别发事件建条目 |
| 2 | FileWritten 发射 | write_file/edit_file 成功 → FileWritten{path}（path 从参数提取） |
| 3 | WorkspaceChanged 发射 | bash 完成（无论成败）→ WorkspaceChanged |
| 4 | enabled=false 无事件 | 不发事件、索引不存在 |
| 5 | 子 agent 隔离 | 每 loop 独立索引与 trimmer 实例 |

#### 🟢 绿 — 实现
`AgentLoopContext` 持有 `Option<Arc<RwLock<ContextIndex>>>` 句柄；工具结果处理点按 tool_name 分支发射事件；loop 退出随 context 释放。

#### 🧪 测试
`cargo test -p visp-core -p visp-daemon`

#### 📦 提交
`feat(core): agent loop 工具完成事件接入索引`

### 6d：ContextOverflow 兜底

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 触发强制剪裁 | provider 返回超限 → 强制剪裁到最小安全集并重试一次 |
| 2 | 重试成功 | 锚点以真实 usage 重建、计数器清零 |
| 3 | 重试仍失败 | 按现有 LlmApi 错误上报，不无限重试 |
| 4 | 非超限错误不触发 | 普通错误走原路径 |

#### 🟢 绿 — 实现
agent_loop 匹配 `LlmError::ContextOverflow` 变体（不做字符串匹配）；强制剪裁复用 PruningTrimmer（忽略 trigger/min_reclaim，保留保护规则取最小安全集）。

#### 🧪 测试
`cargo test -p visp-core`

#### 📦 提交
`feat(core): ContextOverflow 强制剪裁 + 单次重试兜底`

---

## 步骤 7：集成验证与收尾

### 7a：集成场景测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | read→edit→re-read | edit 后旧读取被剪为占位符，配对完整，新读取保留 |
| 2 | 会话恢复 | 恢复后索引重建、首轮不误标 Stale（验收标准 3） |
| 3 | enabled=false 全链路 | 仅工具输出截断，与轮次丢弃不一致是预期（验收标准 4） |
| 4 | 大结果收益口径 | 端到端验证 estimated_saved_tokens 按截断后口径（验收标准 1 末条） |

#### 🧪 测试 / 📦 提交
`cargo test -p visp-context -p visp-core -p visp-daemon`
`test(context): 剪裁端到端集成场景`

### 7b：全量门禁

```
cargo build --workspace
cargo clippy --workspace -- -D warnings
cargo fmt -- --check
cargo test --workspace
```

#### 📦 提交
`chore: 上下文剪裁 V1 收尾（格式化与门禁通过）`

---

## Wave 并行策略

### Wave 1：基础类型 + 索引（2 个并行任务）
- 任务 A（visp-core 类型演进，串行）：1a → 1b
- 任务 B（visp-context 索引，串行）：3a → 3b → 3c

> 无文件交集：A 改 visp-core/{context,message}.rs + 调用点适配；B 全部在 visp-context 新文件。B 只依赖 u64/已有类型，不依赖 A。

### Wave 2：账本 + 错误分类（2 个并行任务）
- 任务 A（agent_loop 账本，串行）：2a → 2b（依赖 1a/1b）
- 任务 B：1c（visp-llm + error.rs，独立文件，不依赖 A）

### Wave 3：策略 + 配置（2 个并行任务）
- 任务 A（visp-context 策略，串行）：4a → 4b → 4c → 4d（依赖 3）
- 任务 B：6a（visp-config，独立包）

### Wave 4：调度执行（1 个串行任务）
- 任务 A：5a → 5b（依赖 1a、2a、3、4；同改 visp-context/lib.rs，必须独占）

### Wave 5：装配 + 兜底（2 个并行任务）
- 任务 A：6b（daemon main/session 装配，依赖 5、6a）
- 任务 B：6d（agent_loop 兜底，依赖 1c、5）

> 6b 改 daemon/{main,service}.rs + session.rs；6d 改 agent_loop.rs。无交集。6c 依赖 6b 的 context 注入，排后。

### Wave 6：事件接入 + 集成（1 个串行任务）
- 任务 A：6c → 7a（依赖 6b、2b；agent_loop.rs 独占）

### Wave 7：全量门禁（1 个任务）
- 任务 A：7b

## 依赖关系总览

```
1a(trait) ──► 2a(账本) ──► 5a(调度) ──► 6b(装配) ──► 6c(事件) ──► 7a ──► 7b
1b(msg字段) ─┘   │            ▲            │
                 │      3a→3b→3c(索引)────┤            1c(错误) ──► 6d(兜底) ──┐
                 │            │                          6a(config) ──► 6b            │
                 └─► 2b(id分配) ─► 6c                     4a..4d(策略) ──► 5a           │
                                                                                        └─► 7b
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | 2 | visp-core、visp-context | 1a/1b、3a/3b/3c | 3+3+5+7+4=22 |
| 2 | 2 | visp-core、visp-llm | 2a/2b、1c | 7+3+5=15 |
| 3 | 2 | visp-context、visp-config | 4a-4d、6a | 4+2+6+3+3=18 |
| 4 | 1 | visp-context | 5a/5b | 10+3=13 |
| 5 | 2 | visp-daemon、visp-core | 6b、6d | 4+4=8 |
| 6 | 1 | visp-core/daemon | 6c、7a | 5+4=9 |
| 7 | 1 | workspace | 7b | 门禁 4 命令 |

合计约 85 个测试用例（含现有测试迁移）。

## 备注

- **行号锚定**：所有 `file:line` 以 `ae456e6` 为准，实施时以函数名/符号定位。
- **D1-D4** 按设计倾向执行；若实施中发现 D1（bash 不失效文件读取）导致明显漏剪，记录到 TODO 不当场改。
- **高危点**：① 记账同步（2a）——history 写入只允许走 commit_message/push_ephemeral 两入口，code review 时重点核对无旁路 push；② 占位符替换（5a）——不得动 role/tool_call_id/tool_calls/条数，否则 provider 校验失败；③ 收益口径（4d/5a）——必须用 for_prompt（8000 截断后）口径，否则 min_reclaim 判断失真。
- **设计留白裁决**：base trimmer 的物理删除发生在 trim 输出副本上（history 本身只做占位符原地替换），"物理删除后索引移除条目"指发送副本中消失的消息，其索引条目标记为随消息移除——实现时以 §5.4 七步流程为准，若与账本不变量冲突，优先保不变量并记录偏差。
- **不做**（沿用设计 §10）：压缩、watcher、restore_context、pinned、参数语义归一化、proto/TUI/ACP 改动。
- **已知限制（TODO 后续）**：V2 外部编辑检测、路径级精细失效、压缩设计、target_ratio 强制。
