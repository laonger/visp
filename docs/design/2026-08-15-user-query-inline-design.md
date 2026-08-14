# 用户查询选项内联化设计

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-web（前端 store + 时间线 + 组件）

## 1. 需求概述

取消用户查询选项的全屏弹窗（UserQueryModal），改为**内联到对话时间线**：

1. 助手发出 `[USER_QUERY]` 时，选项作为对话消息插入时间线（不遮挡对话/抽屉）。
2. 用户可直接在时间线中选择，同时看到抽屉和对话内容。
3. 回答后选项块**保留在时间线**，显示已选状态（高亮所选 + "已选择"标注）。

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 留痕方式 | 时间线留痕（选项作为消息插入，回答后保留） |
| 回答后展示 | 显示已选状态（高亮所选选项 + "已选择"标注） |
| 刷新行为 | 刷新后消失（后端不持久化 user_query 消息——现状如此，不扩展后端） |

## 2. 架构概览

```
改造前：                                   改造后：
┌─ SessionPage ────────────┐              ┌─ SessionPage ────────────┐
│  ChatTimeline (滚动)     │              │  ChatTimeline (滚动)     │
│  MessageComposer (固定)  │              │    ...消息               │
│  UserQueryModal (弹窗)   │              │    [助手的问题+选项] ← 内联│
│  ┌────────────────────┐  │              │  StreamingText          │
│  │  fixed inset-0    │  │              │  MessageComposer (固定)  │
│  │  z-50 遮罩+居中卡片 │  │              └─────────────────────────┘
│  └────────────────────┘  │              （无弹窗、无遮罩，可看抽屉）
└─────────────────────────┘
```

数据流（不变）：
```
user_query 事件 → store.pendingQuery 设置 + 插入消息 → 时间线渲染
用户选择 → respondToQuery(queryId, index) → 更新消息为已选态 + 发送 user_response
```

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-web / stores/chat.ts | `user_query` 事件：设 pendingQuery（交互态）+ **push 一条 user_query 消息**；新增 `answerQuery(queryId, index, text?)` action：更新消息为已选态 + 清 pendingQuery |
| visp-web / Message 类型 | 扩展 `type` 增加 `'user_query'`；新增字段 `queryId?/options?/allowOther?/answered?/selectedIndex?/customText?` |
| visp-web / ChatTimeline.vue | `componentFor` 注册 UserQueryPanel；把 pendingQuery 加入 useAutoScroll 依赖 |
| visp-web / UserQueryPanel.vue | **新增**（改造自 UserQueryModal）：内联卡片，展示问题 + 选项按钮 + allowOther 输入；未答可交互，已答显示所选态 |
| visp-web / SessionPage.vue | **删除** UserQueryModal 挂载（改为时间线内渲染） |

## 4. 数据与交互设计

### 4.1 消息类型扩展（chat.ts）

```ts
// Message.type 增加 'user_query'
type Message = {
  ...
  type: 'user' | 'assistant' | 'thinking' | 'tool_call' | 'tool_result' | 'status' | 'error' | 'usage' | 'image' | 'user_query'
  // user_query 特有字段
  queryId?: string
  options?: string[]
  allowOther?: boolean
  answered?: boolean
  selectedIndex?: number      // 已答时：所选选项索引（-1 = 自定义）
  customText?: string         // 已答自定义文本
}
```

### 4.2 store 处理（chat.ts）

`user_query` 事件 case 改为：
```ts
case 'user_query': {
  this.pendingQuery = { queryId, message, options, allowOther }
  // 时间线留痕：插入一条 user_query 消息（未答态）
  this.messages.push({
    id: nextMessageId++, type: 'user_query',
    content: ev.message, queryId: ev.query_id,
    options: ev.options, allowOther: ev.allow_other,
    answered: false, timestamp: Date.now(),
  })
  break
}
```

新增 `answerQuery(queryId, selectedIndex, customText?)`：
```ts
answerQuery(queryId, selectedIndex, customText?) {
  // 更新对应消息为已选态
  const msg = this.messages.find(m => m.type === 'user_query' && m.queryId === queryId)
  if (msg) { msg.answered = true; msg.selectedIndex = selectedIndex; msg.customText = customText }
  this.clearPendingQuery()   // 交互态清除（消息保留）
}
```

### 4.3 响应发送（useChat.ts）

`respondToQuery` 保持（发 user_response + 调 `store.answerQuery` 标记已选）：
```ts
function respondToQuery(queryId, selectedIndex, text?) {
  wsClient?.send({ type: 'user_response', query_id: queryId, selected_index: selectedIndex, text: text ?? null })
  store.answerQuery(queryId, selectedIndex, text)
}
```

### 4.4 UserQueryPanel 组件（改造 UserQueryModal）

- 由全屏弹窗改为**内联卡片**（消息行样式，`max-w-[85%] rounded-2xl bg-gray-800 px-4 py-2`，与 assistant 消息一致）。
- props：`msg: Message`（读 options/allowOther/answered/selectedIndex）。
- 未答态：显示问题 + 选项按钮（点击 → `useChat().respondToQuery`）+ allowOther textarea。
- 已答态：显示问题 + 各选项（选中项高亮 `bg-blue-600 text-white` + "已选择"标注）+ 自定义文本显示。
- 工具审批模式（options 为空）：回退 `['Allow once', 'Deny', 'Always allow']`（保持现有逻辑）。

## 5. 边界情况

| 场景 | 处理 |
|---|---|
| 未答时切换 tab/会话 | pendingQuery 随会话 reset 清除；消息随会话加载/消失 |
| 重复 user_query（前一个未答） | 每个 queryId 一条消息，pendingQuery 覆盖为最新（交互态只响应最新） |
| allowOther 自定义输入 | 已答态显示自定义文本 |
| 工具审批（空 options） | 回退默认三选项 |
| 已答后事件重复到达 | answered 已 true，不重复响应 |
| 无会话/刷新 | 消息不持久化（现状），刷新后消失 |

## 6. 影响范围

| 文件 | 改动 |
|---|---|
| `visp-web/src/stores/chat.ts` | Message 类型扩展 + user_query case + answerQuery action |
| `visp-web/src/composables/useChat.ts` | respondToQuery 调 answerQuery |
| `visp-web/src/components/chat/UserQueryPanel.vue` | **新增**（改造自 UserQueryModal） |
| `visp-web/src/components/chat/ChatTimeline.vue` | componentFor 注册 + autoScroll 依赖 |
| `visp-web/src/pages/SessionPage.vue` | 删除 UserQueryModal 挂载 |
| `visp-web/src/components/UserQueryModal.vue` | 删除（被 UserQueryPanel 替代）或保留仅复用逻辑 |
| 测试 | store user_query 测试；UserQueryPanel 组件测试；ChatTimeline 注册测试 |

## 7. 测试策略（TDD 重点）

1. **store**：user_query 事件 → push 消息 + 设 pendingQuery；answerQuery → 消息 answered/selectedIndex 更新 + 清 pendingQuery。
2. **UserQueryPanel**：未答渲染选项/allowOther；点击选项调 respondToQuery；已答显示高亮 + "已选择"；工具审批回退选项。
3. **ChatTimeline**：user_query 消息渲染为 UserQueryPanel。
4. **useChat**：respondToQuery 发 user_response + 标记已答。

## 8. 验证标准

- 前端新增测试通过；`vitest run` 无回归；`vue-tsc --noEmit` 0 错误。
- 手动验证（可选）：对话中触发 [USER_QUERY]，选项内联显示，选择后保留已选态，抽屉/对话不被遮挡。
