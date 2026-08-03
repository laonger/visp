# Frontend 子 Agent UI 设计（参考 visp-cli）

## 1. 背景与问题

visp frontend（Vue 3 + Pinia + Tailwind）当前的子 agent（subagent）展示存在严重缺陷，相比之下 visp-cli（ratatui TUI）有成熟的两级呈现设计。

### 当前问题

1. **`spawn_request` 事件被丢弃**：`stores/chat.ts` 的 handleEvent 对 `spawn_request` 直接 `// Ignored in Phase 1`，子 agent 调用信息完全不展示。进一步核查发现：**后端从未广播 `spawn_request` 事件**（它只是 `AgentMessage` 变体，非 `AgentEvent`，event_hub 无对应分支），前端该分支为死代码。
2. **事件无层级路由**：所有事件（主/子 agent）无差别 push 进单一 `messages` 数组。后端已通过 WS 广播 `session_id` / `parent_session_id` / `agent_name` / `parent_session_name`，前端完全没利用。
3. **streamingText 全局单份**：子 agent 的 `text_delta` 会覆盖主 agent 的流式文本，造成串扰。
4. **子 agent 无独立视图**：子 agent 的 thinking / tool calls / 结果全部混入主对话，无法追踪。
5. **无状态反馈**：子 agent 的 running/done/error 生命周期无处体现。
6. **无交互**：无折叠/展开、无详情查看入口。
7. **usage 全局累加**：子 agent token 污染主 agent 的 usage 统计。

### visp-cli 的设计精髓（借鉴目标）

1. **两级呈现**：主对话内紧凑可折叠的 AgentCall 卡片（prompt 摘要 + 状态 + 跳转入口），完整执行过程在独立子 tab。
2. **状态先行**：`▶/✓/✗` + 颜色（黄/绿/红）让子 agent 生命周期一眼可见。
3. **后台隔离**：子 agent 事件不阻塞主界面，用户可随时切换查看。

## 2. 设计目标

- 在主对话流中以**AgentCall 折叠卡片**呈现子 agent 调用，不打断主流程
- 提供**右侧抽屉**展示子 agent 完整执行过程（thinking / tool calls / text / usage）
- 子 agent 事件与主 agent 事件**分层隔离**，互不串扰
- 子 agent 生命周期状态**清晰可见**
- 不依赖后端改动（纯前端实现，基于现有 WS 事件）

## 3. 约束与关键机制

### 3.1 事件层级信息（后端已提供）

每条 WS 事件（`SerializableAgentEvent`）携带：
- `session_id`：事件归属的 session（主 agent = 主 session；子 agent = 子 agent 新 UUID session）
- `parent_session_id`：父 session（子 agent 事件 = 主 session；主 agent 事件 = null）
- `agent_name`：发出事件的 agent 名
- `parent_session_name`：父 agent 名

**这是前端区分主/子 agent 事件的唯一可靠依据。**

### 3.2 关联机制（关键约束）

主 agent 调用子 agent 在协议层表现为一次 `tool_call`（`AgentTool`，tool_name = 子 agent 名，参数 = `{prompt}`）。但：

- `tool_call` 事件的 call_id = **LLM 生成的 id**（如 `call_abc`）
- `AgentTool::execute` 内部生成的 spawn `call_id` = **全新 UUID**，两者不相同
- 子 agent 事件流中**没有** `tool_call_id` / `parent_tool_call_id` 字段
- `spawn_request` 事件后端从未广播，无法使用

**因此前端只能采用 CLI 同款的名称+顺序匹配**：
- 子 agent 首个事件到达时，用 `event.agent_name` 匹配主消息流中"最近的、未关联的、`toolName == agent_name` 的 `tool_call`"，绑定 `event.session_id`
- 幂等：已关联的 `tool_call` 不再参与匹配

**已知限制**：同名 agent 并发 spawn 时顺序匹配可能错绑。主 agent 通常串行 spawn，可接受。精确关联需后端改造（建立 LLM id ↔ sub_session_id 映射），不在本次范围。

### 3.3 子 agent 完成信号

子 agent 完成后，主 agent 流中那次 `tool_call` 的 `tool_result` 到达（call_id = LLM id，与 tool_call 配对）。`tool_result` 内容为子 agent 最终结果文本，`is_error` 标志成败。**`tool_result` 事件不带子 agent session_id**，靠 call_id 与 tool_call 配对即可。

## 4. 数据流与事件路由

### 4.1 路由规则

`handleEvent` 收到事件后，按 `session_id` 分流：

- **主 agent 事件**（`session_id == 当前主 session`）：进主消息流（现有逻辑），更新主 streamingText / 主 usage
- **子 agent 事件**（`parent_session_id == 当前主 session`）：路由到 `subagents` map 中对应 `session_id` 条目的独立消息流，更新该子 agent 的 streamingText / usage
- **其他**（更深层级嵌套）：本次忽略（见边界情况）

### 4.2 关联升级流程

1. 主 agent 发起子 agent 调用 -> 主消息流出现 `tool_call`（toolName = 子 agent 名），暂以普通 ToolCallBlock 渲染（running 态）
2. 子 agent 首个事件到达 -> 触发关联匹配：找到主消息流中匹配的未关联 `tool_call`，绑定 `sub_session_id` -> 该 `tool_call` 升级为 AgentCall（标记 `agentCallBindings[callId] = subSessionId`）
3. 子 agent 后续事件 -> 路由到对应 subagent 独立流
4. `tool_result` 到达 -> 按 call_id 更新主消息流该 tool_call 的结果与状态（done/error），同时更新 subagent 状态

### 4.3 streamingText 分桶

- 主 streamingText 仅由主 agent 事件更新
- 每个 subagent 维护自己的 streamingText
- 彻底解决子 agent 流式文本覆盖主 agent 的串扰问题

### 4.4 usage 分桶

- 主 usage 仅由主 agent 事件累加
- 每个 subagent 维护自己的 usage
- 抽屉中展示该子 agent 独立 usage

## 5. 状态结构（职责）

### 5.1 chat store 新增状态

- `subagents: Map<subSessionId, SubagentState>`：每个子 agent 的独立状态
  - `agentName`、`status`（pending/running/done/error）、`messages`（独立消息流）、`streamingText`、`usage`、`associatedCallId`（关联的主流程 tool_call callId）、`taskPrompt`（从 tool_call arguments.prompt 提取）
- `agentCallBindings: Map<callId, subSessionId>`：主流程 tool_call -> 子 agent session 的绑定关系
- `activeSubagentId: string | null`：当前打开抽屉的子 agent session id

### 5.2 SubagentState 状态机

- `pending`：tool_call 已出现但尚未关联子 agent session（等待子 agent 首帧）
- `running`：已关联，子 agent 执行中
- `done`：tool_result 到达且非 error
- `error`：tool_result 到达且 is_error，或子 agent 发出 error 事件

## 6. 组件职责

### 6.1 新增 AgentCallCard.vue（主对话内折叠卡片）

职责：在主对话流中替代普通 ToolCallBlock，渲染子 agent 调用。

- **头部**：`🤖 agentName` + 状态符号（▶黄 running / ✓绿 done / ✗红 error）+ 右侧"查看详情"入口
- **折叠态**：task prompt 首行摘要 + 结果首行摘要（done/error 时）
- **展开态**：完整 task prompt + 完整结果
- **交互**：点击卡片整体切换折叠/展开；点击"查看详情"设置 `activeSubagentId` 打开抽屉
- **视觉**：紫色调（参考 CLI `AGENT_CALL` 深紫底 + Magenta 前景），与普通工具调用（深灰）明显区分

### 6.2 新增 SubagentDrawer.vue（右侧抽屉）

职责：展示选中子 agent 的完整执行过程。

- **头部**：agent_name + 状态符号 + 关闭按钮
- **内容区**：复用现有 ThinkingBlock / ToolCallBlock / AssistantMessage / StreamingText 组件，渲染该子 agent 的独立 messages 流与 streamingText
- **尾部**：该子 agent 的独立 usage 徽章
- **行为**：从右侧滑入，覆盖主对话右侧区域；ESC 或点击关闭按钮关闭；关闭后子 agent 继续后台运行，状态持续更新，可重开

### 6.3 修改 ChatTimeline.vue

- 渲染 `tool_call` 消息时，查询 `agentCallBindings`：若该 callId 已绑定 subSessionId，渲染 `AgentCallCard`；否则渲染现有 `ToolCallBlock`
- 升级是原地切换（tool_call 先以 ToolCallBlock 显示，子 agent 首帧到达后切换为 AgentCallCard）

### 6.4 修改 stores/chat.ts

- handleEvent 增加分层路由逻辑（主/子 agent 事件分流）
- 实现关联匹配（子 agent 首帧 -> 绑定 tool_call）
- streamingText / usage 按 session 分桶
- tool_result 到达时同步更新 subagent 状态
- 暴露 `activeSubagentId` 及 setter 供抽屉使用

### 6.5 修改 SessionPage.vue

- 在主对话区右侧接入 `SubagentDrawer`（条件渲染：`activeSubagentId !== null`）

## 7. 交互流程

1. 主 agent 发起子 agent 调用 -> 主消息流出现 tool_call，暂以 ToolCallBlock 显示（spinner）
2. 子 agent 首帧到达 -> 关联绑定 -> 原地升级为 AgentCallCard（running 态，紫色卡片）
3. 用户可点击 AgentCallCard 展开看 prompt/结果摘要，或点"查看详情"打开右侧抽屉
4. 抽屉内实时展示该子 agent 的 thinking / tool calls / 流式文本 / usage
5. 子 agent 完成 -> tool_result 到达 -> AgentCallCard 变 done/error 态，抽屉内同步更新
6. 用户关闭抽屉 -> 主对话继续；子 agent 状态变化仍反映在卡片上

## 8. 边界情况处理

- **同名 agent 并发 spawn**：顺序匹配可能错绑。主 agent 通常串行 spawn，可接受；不做特殊处理。
- **子 agent 首帧到达时主消息流无匹配 tool_call**：忽略该关联尝试（不应发生，子 agent 事件流不应早于 tool_call）。
- **用户关闭抽屉后子 agent 继续运行**：卡片状态持续更新，抽屉可重开查看最新状态。
- **多个子 agent 同时运行**：多个 AgentCallCard 并列；抽屉一次显示一个，通过点击不同卡片切换 `activeSubagentId`。
- **子 agent 嵌套（子 agent 再 spawn 子 agent）**：本次只处理一层（`parent_session_id == 主 session`）。更深层级事件（`parent_session_id` 是某个子 session）本次忽略，作为后续迭代。
- **子 agent error**：AgentCallCard 显示 ✗ 红色 + 错误结果；抽屉内展示错误详情。

## 9. 影响范围

### 前端（本次改动）

**类型**
- `frontend/src/api/types.ts`：Message 类型无需扩展协议（复用现有 tool_call/tool_result）；可能新增 SubagentState 相关类型定义

**状态管理**
- `frontend/src/stores/chat.ts`：核心改动（分层路由、关联匹配、状态分桶、activeSubagentId）

**新增组件**
- `frontend/src/components/chat/AgentCallCard.vue`
- `frontend/src/components/chat/SubagentDrawer.vue`

**修改组件**
- `frontend/src/components/chat/ChatTimeline.vue`：tool_call 渲染分支
- `frontend/pages/SessionPage.vue`（或等效布局文件）：接入抽屉

**样式**
- 新增 AgentCall 紫色调样式（Tailwind 类）

### 后端

**无改动**。本次纯前端实现，基于现有 WS 事件。`spawn_request` 死代码分支可保留或清理（非必需）。

## 10. 不在本次范围

- sidebar 子 session 树形展示
- 历史回放子 agent（需后端 sessions.rs 增加 `agent_call` kind + 建立历史关联）
- 后端精确关联（LLM call id ↔ sub_session_id 映射下发）
- `spawn_request` 事件的实际广播与利用
- 子 agent 多层嵌套的完整可视化
- 按 agent 的 usage 聚合统计面板（本次仅在抽屉内展示单个子 agent usage）

## 11. 验证标准

- 主 agent 调用子 agent 时，主对话出现紫色 AgentCallCard，显示 agent 名 + running 状态符号
- 子 agent 的 thinking / tool calls / 流式文本不再混入主对话，主 streamingText 不被覆盖
- 点击"查看详情"打开右侧抽屉，展示该子 agent 完整执行过程
- 子 agent 完成/出错时，卡片状态符号更新为 ✓/✗
- 多个子 agent 并列时各自独立，互不串扰
- 主 agent usage 不再包含子 agent token
