# Frontend 子 Agent UI 工作计划

## 概述

基于设计文档 `docs/design/visp-design-frontend-subagent-ui.md`，为 visp frontend 实现子 agent UI（AgentCallCard + SubagentDrawer + 事件分层路由）。

**前置现状**：前端零测试设施，必须先搭建 vitest 测试环境。
**技术栈**：Vue 3 + Pinia 4 + Vite 8.2.0 + TypeScript 6 + vue-tsc（project references）
**测试栈**：vitest@^4.1.9（必须 4.x 才支持 vite 8）+ @vue/test-utils@^2.4.11 + happy-dom + @pinia/testing
**测试命令**：`npx vitest run` | **类型检查**：`npx vue-tsc -b --noEmit`

## 步骤 1：搭建测试设施

### 1a：安装依赖 + 配置 vitest

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | dummy 测试通过 | `expect(1 + 1).toBe(2)` 验证 vitest 可运行 |

#### 🟢 绿 - 实现
- 安装 devDependencies：vitest、@vue/test-utils、happy-dom、@vitest/coverage-v8、@pinia/testing
- 新增 `frontend/vitest.config.ts`：environment=happy-dom, globals=true, setupFiles=./src/test/setup.ts
- 新增 `frontend/src/test/setup.ts`（空 setup，占位）
- `tsconfig.json`（根）compilerOptions.types 增加 `vitest/globals`
- `package.json` scripts 增加：`test`（vitest run）、`test:watch`（vitest）、`typecheck`（vue-tsc -b --noEmit）

#### 🧪 测试 -> 🔍 类型检查
```
cd frontend && npx vitest run && npx vue-tsc -b --noEmit
```

#### 📦 提交
`chore(frontend): setup vitest test infrastructure`

## 步骤 2：store 类型与状态结构

### 2a：定义 SubagentState 类型 + store 新增状态字段

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | store 初始 subagents 为空 Map | `useChat().subagents.size === 0` |
| 2 | store 初始 agentCallBindings 为空 Map | `useChat().agentCallBindings.size === 0` |
| 3 | store 初始 activeSubagentId 为 null | `useChat().activeSubagentId === null` |

#### 🟢 绿 - 实现
- `types.ts` 新增 `SubagentState` 接口（agentName, status, messages, streamingText, usage, associatedCallId, taskPrompt, result, isError）
- `types.ts` 新增 `SubagentStatus` 类型（'pending' | 'running' | 'done' | 'error'）
- `chat.ts` store state 增加 `subagents`、`agentCallBindings`、`activeSubagentId` 三个字段

#### 🧪 测试 -> 🔍 类型检查
```
cd frontend && npx vitest run && npx vue-tsc -b --noEmit
```

#### 📦 提交
`feat(frontend): add subagent state types and store fields`

## 步骤 3：store 事件路由逻辑（TDD 核心，串行）

### 3a：主/子 agent 事件分流路由

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 主 agent 事件进主 messages | session_id==主session 的事件 push 到主 messages |
| 2 | 子 agent 事件进 subagents 独立流 | parent_session_id==主session 的事件路由到 subagents[session_id].messages |
| 3 | 子 agent 首帧自动创建 subagent 条目 | 首次收到子 agent 事件时创建 SubagentState（status=running） |
| 4 | 无关 session 事件被忽略 | 既非主 session 也非其子 agent 的事件不产生副作用 |

#### 🟢 绿 - 实现
- handleEvent 开头判断 `event.session_id` 与当前主 session 关系
- 主 agent 事件走现有逻辑；子 agent 事件路由到 subagents map（自动建条目）
- 需要当前主 session id（从 store 现有 state 或 route 获取）

#### 📦 提交
`feat(frontend): route events by session_id`

### 3b：关联匹配（tool_call ↔ subagent session）

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 子 agent 首帧绑定匹配的未关联 tool_call | toolName==agent_name 且未绑定的最近 tool_call 被绑定 subSessionId |
| 2 | 已关联的 tool_call 不再参与匹配（幂等） | 第二个子 agent 帧不重复绑定 |
| 3 | 无匹配 tool_call 时不崩溃 | 主消息流无匹配项时安全跳过 |
| 4 | taskPrompt 从 tool_call arguments.prompt 提取 | 绑定时解析 arguments JSON 取 prompt 存入 SubagentState.taskPrompt |

#### 🟢 绿 - 实现
- 子 agent 首帧触发关联：在主 messages 中 find 最近未绑定且 toolName==agent_name 的 tool_call
- 命中后写入 agentCallBindings[callId]=subSessionId，更新 subagent.associatedCallId 与 taskPrompt
- 幂等：subagent.associatedCallId 已存在则跳过

#### 📦 提交
`feat(frontend): associate tool_call with subagent session`

### 3c：streamingText 分桶

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 主 agent text_delta 更新主 streamingText | 主 session 的 text_delta 拼接主 streamingText |
| 2 | 子 agent text_delta 不影响主 streamingText | 子 agent 的 text_delta 拼接对应 subagent.streamingText，主 streamingText 不变 |
| 3 | 子 agent done 清空其 streamingText | 子 agent done 事件清空对应 subagent.streamingText 并落定为消息 |

#### 🟢 绿 - 实现
- text_delta 事件按 session 分流：主 session 更新 store.streamingText；子 session 更新 subagent.streamingText
- done 事件按 session 分流落定 streamingText 到 messages

#### 📦 提交
`feat(frontend): bucket streamingText by session`

### 3d：usage 分桶 + tool_result 状态同步

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 主 agent usage_info 累加到主 usage | 主 session usage 不含子 agent token |
| 2 | 子 agent usage_info 累加到对应 subagent usage | 子 session usage 独立分桶 |
| 3 | tool_result 非错误时 subagent 状态变 done | tool_result is_error=false -> subagent.status='done' |
| 4 | tool_result 错误时 subagent 状态变 error | tool_result is_error=true -> subagent.status='error' |
| 5 | tool_result 内容存入 subagent.result | 结果文本落定到 SubagentState |

#### 🟢 绿 - 实现
- usage_info 按 session 分桶累加
- tool_result 到达时（按 callId 查 agentCallBindings 反查 subSessionId）更新对应 subagent 状态与结果

#### 📦 提交
`feat(frontend): bucket usage and sync subagent status on tool_result`

### 3e：activeSubagentId 管理

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | setActiveSubagent(id) 设置 activeSubagentId | 调用后 activeSubagentId===id |
| 2 | setActiveSubagent(null) 清空 | 调用后 activeSubagentId===null |

#### 🟢 绿 - 实现
- store 新增 action setActiveSubagent(id: string | null)

#### 📦 提交
`feat(frontend): manage activeSubagentId`

## 步骤 4：组件实现（Wave 并行）

### 4a：AgentCallCard.vue（主对话折叠卡片）

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 渲染 agent 名 | 显示 subagent.agentName |
| 2 | running 状态显示 ▶ 黄色 | status=running 时状态符号与颜色类 |
| 3 | done 状态显示 ✓ 绿色 | status=done 时状态符号与颜色类 |
| 4 | error 状态显示 ✗ 红色 | status=error 时状态符号与颜色类 |
| 5 | 折叠态显示 taskPrompt 首行 | 默认折叠，显示 prompt 摘要 |
| 6 | done/error 折叠态显示 result 首行 | 有结果时显示结果摘要 |
| 7 | 点击卡片切换折叠/展开 | 点击后折叠态反转 |
| 8 | 点击"查看详情"触发 setActiveSubagent | 点击按钮调用 store.setActiveSubagent(subSessionId) |
| 9 | 紫色主题样式类存在 | 容器含紫色背景/边框类 |

#### 🟢 绿 - 实现
- 新增 `components/chat/AgentCallCard.vue`
- props: subSessionId；从 store 读取对应 subagent 状态
- 头部 🤖 + agentName + 状态符号 + 查看详情按钮
- 折叠/展开内容区（prompt + result）
- 紫色 Tailwind 样式（参考 CLI AGENT_CALL 深紫 #2A1A3E）

#### 📦 提交
`feat(frontend): add AgentCallCard component`

### 4b：SubagentDrawer.vue（右侧抽屉）

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | activeSubagentId 为 null 时不渲染 | v-if 条件 |
| 2 | 有值时渲染抽屉显示 agent 名 + 状态 | 头部信息 |
| 3 | 渲染子 agent messages 流 | 复用 ThinkingBlock/ToolCallBlock/AssistantMessage 渲染 subagent.messages |
| 4 | 显示子 agent streamingText | 流式文本区 |
| 5 | 显示子 agent usage | usage 徽章 |
| 6 | 点击关闭按钮调用 setActiveSubagent(null) | 关闭交互 |

#### 🟢 绿 - 实现
- 新增 `components/chat/SubagentDrawer.vue`
- v-if="activeSubagentId"，从 store 读取对应 subagent
- 头部 + 内容区（复用现有组件渲染 messages）+ 流式文本 + usage
- 右侧滑入样式，关闭按钮

#### 📦 提交
`feat(frontend): add SubagentDrawer component`

## 步骤 5：集成（Wave 并行）

### 5a：ChatTimeline.vue 修改

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | tool_call 未绑定 subSessionId 渲染 ToolCallBlock | agentCallBindings 无该 callId |
| 2 | tool_call 已绑定 subSessionId 渲染 AgentCallCard | agentCallBindings 有该 callId |
| 3 | 绑定后从 ToolCallBlock 切换为 AgentCallCard | 同一 callId 绑定前后渲染组件切换 |

#### 🟢 绿 - 实现
- ChatTimeline 的 componentFor/tool_call 分支查询 agentCallBindings
- 已绑定则渲染 AgentCallCard（传 subSessionId），否则现有 ToolCallBlock

#### 📦 提交
`feat(frontend): render AgentCallCard for bound tool_calls`

### 5b：SessionPage.vue 修改

#### 🔴 红 - 测试
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | activeSubagentId 非空时渲染 SubagentDrawer | 抽屉条件渲染 |
| 2 | 抽屉接入布局不影响主对话 | 布局结构正确 |

#### 🟢 绿 - 实现
- SessionPage 布局右侧接入 SubagentDrawer

#### 📦 提交
`feat(frontend): integrate SubagentDrawer into SessionPage`

## Wave 并行策略

### Wave 1：测试设施（1 任务，串行）
任务: 1a

### Wave 2：store 基础（1 任务，串行，依赖 Wave 1）
任务: 2a

### Wave 3：store 路由 TDD（1 任务，串行，依赖 Wave 2）
任务: 3a -> 3b -> 3c -> 3d -> 3e（严格串行，后者依赖前者）

### Wave 4：组件实现（2 任务，并行，依赖 Wave 3）
- 任务 A: 4a AgentCallCard
- 任务 B: 4b SubagentDrawer

### Wave 5：集成（2 任务，并行，依赖 Wave 4）
- 任务 A: 5a ChatTimeline（依赖 4a）
- 任务 B: 5b SessionPage（依赖 4b）

## 依赖关系总览

```
Wave 1 (测试设施)
  └─ Wave 2 (类型与状态)
       └─ Wave 3 (store 路由 3a→3b→3c→3d→3e 串行)
            └─ Wave 4 (4a AgentCallCard ∥ 4b SubagentDrawer 并行)
                 ├─ Wave 5a (ChatTimeline, 依赖 4a)
                 └─ Wave 5b (SessionPage, 依赖 4b) 并行
```

## 测试覆盖汇总

| Wave | 并行数 | 模块 | 步骤 | 测试用例数 |
|------|--------|------|------|-----------|
| 1 | 1 | 测试设施 | 1a | 1 |
| 2 | 1 | types/store | 2a | 3 |
| 3 | 1 | store 路由 | 3a-3e | 4+4+3+5+2 = 18 |
| 4 | 2 | 组件 | 4a, 4b | 9+6 = 15 |
| 5 | 2 | 集成 | 5a, 5b | 3+2 = 5 |
| **合计** | | | | **42** |

## 备注

- **erasableSyntaxOnly**：tsconfig 开启此选项，测试代码与实现均不得使用 enum/namespace/parameter properties 等需运行时 emit 的 TS 语法。
- **关联匹配限制**：同名 agent 并发 spawn 可能错绑（设计文档已说明，可接受）。
- **组件测试**：使用 setActivePinia(createPinia()) + 手动 dispatch 事件构造 store 状态，集成度高于纯 mock。
- **执行委托**：store 逻辑（Wave 2-3）委托 @fixer 做 TDD；组件实现（Wave 4-5）测试委托 @fixer、UI 实现委托 @designer。
- **手动验证**：全部完成后启动 `dev.sh dev` 实际触发子 agent 调用，验证 AgentCallCard 与抽屉交互。
