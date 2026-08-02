# visp Web Client 工作计划

## 概述

基于 `docs/design/visp-web-client.md` 设计文档，实现 visp Web Client Phase 1 MVP。

两条并行工作线：
- **后端（daemon 改动）**：新增 HTTP/WS server、EventHub、共享 pending_queries、WS handler
- **前端（Vue 3 应用）**：从零搭建 Vue 项目，实现会话管理、聊天、流式渲染

前端依赖后端 API，但前端项目搭建和组件开发可与后端并行（用 mock 数据）。

---

## 依赖关系总览

```
Wave 1 (后端基础 + 前端脚手架，并行)
  ├── 1a: daemon 配置 + Cargo.toml + AppState 提取
  ├── 1b: SerializableAgentEvent + EventHub
  └── 1c: 前端项目脚手架
        │
Wave 2 (后端 API + 前端 API 层，并行)
  ├── 2a: REST API (sessions/health) + WS 协议定义
  ├── 2b: gRPC service.rs 改造 (event_hub.subscribe)
  └── 2c: 前端 API 客户端 + 类型定义 + WS 客户端
        │
Wave 3 (后端 WS handler + 前端状态管理，并行)
  ├── 3a: WS handler 完整实现 (inbound/outbound)
  ├── 3b: 前端 ChatStore + composables
  └── 3c: 前端布局 + 会话列表 UI
        │
Wave 4 (集成联调，串行)
  ├── 4a: 前端聊天 UI (timeline + composer + markdown)
  ├── 4b: 前端工具调用 + UserQuery Modal + 模型切换
  └── 4c: 端到端集成测试
```

---

## Wave 1：后端基础 + 前端脚手架（3 个并行任务）

### 任务 A：后端基础

#### 1a：daemon 配置 + Cargo.toml + AppState 提取

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | `DaemonConfig` 解析含 `http_listen_addr` 的 TOML |
| 2 | `DaemonConfig` 缺省 `http_listen_addr` 时默认 `127.0.0.1:8080` |
| 3 | `AppState` 构造后各字段非空（session_mgr、client_tx、event_hub、pending_queries） |

##### 🟢 绿 - 实现

- `config.rs`：`DaemonSection` 新增 `http_listen_addr` 字段，默认 `127.0.0.1:8080`
- `Cargo.toml`：新增 `axum`（含 ws feature）、`tower-http`（含 cors feature）依赖
- `http/mod.rs`：定义 `AppState` struct，包含 session_mgr、client_tx、cancel_tx、event_hub、pending_queries、model_configs 等
- `main.rs`：将现有组件初始化提取为 AppState，同时传给 gRPC service 和 axum router

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon -- config::tests
cargo check -p visp-daemon
```

##### 📦 提交

`feat(daemon): add http config, AppState, and axum dependency`

---

#### 1b：SerializableAgentEvent + EventHub

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | `AgentEvent::TextDelta` -> `SerializableAgentEvent` 转换，字段正确 |
| 2 | `AgentEvent::UserQuery` 转换时 oneshot 被提取并存入 pending_queries |
| 3 | `AgentEvent::UserQuery` 转换后 SerializableAgentEvent 不含 oneshot |
| 4 | EventHub subscribe 后能收到广播的 SerializableAgentEvent |
| 5 | EventHub 多 subscriber 各自独立收到事件 |
| 6 | EventHub unsubscribe 后不再收到事件 |
| 7 | EventHub UserQuery 事件：oneshot 存入共享 pending_queries，subscriber 收到不含 oneshot 的版本 |

##### 🟢 绿 - 实现

- `http/event.rs`：定义 `SerializableAgentEvent` struct + `SerializableEvent` enum（含 session_id/agent_name 字段），实现 `From<AgentEventFrame>` 转换逻辑
- `http/event_hub.rs`：定义 `EventHub` struct
  - 持有 `mpsc::Receiver<AgentEventFrame>`
  - 后台 task：读取 frame，UserQuery 时提取 oneshot 存入共享 pending_queries，转为 SerializableAgentEvent 广播
  - `subscribe() -> (ConnId, mpsc::Receiver<SerializableAgentEvent>)`
  - `unsubscribe(ConnId)`
- `main.rs`：创建 EventHub 实例，将 orchestrator_grpc_rx 传给 EventHub

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon -- http::event_hub
cargo check -p visp-daemon
```

##### 📦 提交

`feat(daemon): add SerializableAgentEvent and EventHub broadcast dispatcher`

---

### 任务 B：前端脚手架

#### 1c：前端项目初始化

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | `npm run dev` 启动 Vite dev server 成功 |
| 2 | 浏览器访问 localhost:5173 显示空白 Vue 应用 |
| 3 | `npm run build` 产出 dist/ 目录 |
| 4 | TailwindCSS 类名生效（页面背景色变化） |
| 5 | TanStack Query Vue 插件挂载成功（devtools 可见） |

##### 🟢 绿 - 实现

- `frontend/` 目录：`npm create vite@latest` 初始化 Vue + TS 项目
- 安装依赖：`vue`、`vue-router`、`pinia`、`@tanstack/vue-query`、`@tanstack/vue-virtual`、`tailwindcss`、`@tailwindcss/vite`、`markdown-it`、`highlight.js`
- `vite.config.ts`：配置 proxy 转发 `/api/*` 到 `localhost:8080`
- `tailwind.config.ts` + `src/index.css`：TailwindCSS 入口
- `src/main.ts`：createApp + Vue Router + Pinia + VueQueryPlugin
- `src/App.vue`：根组件，`<router-view />`

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npm run build
```

##### 📦 提交

`feat(frontend): scaffold Vue 3 + Vite + TailwindCSS + TanStack Query project`

---

## Wave 2：后端 API + 前端 API 层（3 个并行任务）

### 任务 A：后端 REST + WS 协议

#### 2a：REST API + WS 协议定义 + 历史回放提取

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | GET `/api/health` 返回 200，body 含 alive/version/uptime |
| 2 | GET `/api/sessions` 返回会话列表 JSON |
| 3 | POST `/api/sessions` 创建会话，返回 Session JSON |
| 4 | GET `/api/sessions/:id` 返回单个会话 JSON |
| 5 | DELETE `/api/sessions/:id` 返回 200 |
| 6 | `build_replay_frames()` 对有历史的 session 返回正确的 frames + user_inputs |
| 7 | `build_replay_frames()` 对空 session 返回空列表 |
| 8 | `build_replay_frames()` 包含子 session 的 BFS 遍历 |
| 9 | WS 协议消息 serde 序列化/反序列化 round-trip 正确 |

##### 🟢 绿 - 实现

- `http/dto.rs`：Session/HealthStatus/Model 等 JSON DTO 定义（serde Serialize）
- `http/routes/health.rs`：GET `/api/health`
- `http/routes/sessions.rs`：CRUD `/api/sessions`
- `http/ws/protocol.rs`：`ClientMessage`（反序列化）和 `ServerMessage`（序列化）的 serde 类型定义
- `http/replay.rs`：提取 `build_replay_frames(session_mgr, session_id) -> (Vec<SerializableAgentEvent>, Vec<String>)`，从现有 `service.rs:760-920` 逻辑提取
- `http/mod.rs`：axum Router 组装，CORS 中间件配置
- `main.rs`：启动 axum server（与 gRPC 并行 tokio::spawn）

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon -- http::routes
cargo test -p visp-daemon -- http::replay
cargo check -p visp-daemon
```

##### 📦 提交

`feat(daemon): add REST API, WS protocol types, and extract replay logic`

---

### 任务 B：gRPC service 改造

#### 2b：gRPC chat() 改用 EventHub

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | gRPC chat() 连接后通过 event_hub.subscribe() 获得事件流 |
| 2 | gRPC chat() outbound task 从 subscriber receiver 读取 SerializableAgentEvent 并转为 proto ServerMessage |
| 3 | gRPC chat() inbound task UserResponse 从共享 pending_queries 取 oneshot |
| 4 | 现有 CLI gRPC 集成测试仍然通过（回归验证） |
| 5 | CLI 连接 + 发消息 + 收流式响应 + Done 完整流程正常 |

##### 🟢 绿 - 实现

- `service.rs`：`CoderDaemonService` 新增 `event_hub: Arc<EventHub>` 和 `pending_queries: Arc<Mutex<HashMap>>` 字段
- `service.rs`：`chat()` 方法改动：
  - 移除 `self.orchestrator_grpc_rx.lock().unwrap().take()`
  - 改为 `self.event_hub.subscribe().await`
  - outbound task 从 subscriber receiver 读取 SerializableAgentEvent，转为 proto ServerMessage
  - inbound task UserResponse 从共享 pending_queries 取 oneshot（移除原有 daemon 层 pending_queries）
- `main.rs`：创建共享 pending_queries，传给 EventHub 和 CoderDaemonService

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon
cargo test -p visp-agent
```

##### 📦 提交

`refactor(daemon): gRPC chat() uses EventHub instead of direct receiver take`

---

### 任务 C：前端 API 层

#### 2c：前端 API 客户端 + 类型定义 + WS 客户端

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | `fetchSessions()` 调用 GET /api/sessions 返回类型正确 |
| 2 | `createSession()` 调用 POST /api/sessions 返回 Session |
| 3 | `deleteSession()` 调用 DELETE /api/sessions/:id |
| 4 | `fetchHealth()` 调用 GET /api/health 返回 HealthStatus |
| 5 | WebSocketClient connect 后 onOpen 回调触发 |
| 6 | WebSocketClient send 序列化 JSON 正确 |
| 7 | WebSocketClient onMessage 解析 JSON 并按 type 分发 |
| 8 | WebSocketClient 断线后自动重连（3 次指数退避） |

##### 🟢 绿 - 实现

- `src/api/types.ts`：TypeScript 类型定义（Session、HealthStatus、ServerMessage、ClientMessage 等，对应 WS 协议）
- `src/api/client.ts`：fetch 封装的 REST 客户端
- `src/api/websocket.ts`：WebSocketClient 类，管理连接、重连、消息分发

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npx tsc --noEmit
```

##### 📦 提交

`feat(frontend): add API client, TypeScript types, and WebSocket client`

---

## Wave 3：后端 WS handler + 前端状态管理（3 个并行任务）

### 任务 A：后端 WS handler

#### 3a：WS handler 完整实现

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | WS 连接 /api/chat 成功，event_hub.subscribe 被调用 |
| 2 | WS 发送 user_input -> client_tx.send 被调用 |
| 3 | WS 发送 cancel -> cancel_tx.send 被调用 |
| 4 | WS 发送 user_response -> 共享 pending_queries 被查询 |
| 5 | WS 发送 config_update -> session_mgr.update_config 被调用，返回 StatusUpdate |
| 6 | WS 发送 join_session -> build_replay_frames 被调用，历史帧通过 WS 回放 |
| 7 | WS outbound：SerializableAgentEvent -> JSON 正确序列化发送 |
| 8 | WS 断开 -> event_hub.unsubscribe 被调用 |
| 9 | EventHub 广播事件时 WS subscriber 收到 JSON |
| 10 | CLI (gRPC) 和 Web (WS) 同时连接，都收到事件广播 |

##### 🟢 绿 - 实现

- `http/ws/handler.rs`：WS 连接处理
  - 连接时：event_hub.subscribe() 获得 receiver
  - inbound task：读 WS JSON -> 反序列化 ClientMessage -> 按类型处理（user_input/cancel/user_response/config_update/join_session）
  - outbound task：读 subscriber receiver -> SerializableAgentEvent 序列化为 JSON -> 发送 WS
  - 断开时：event_hub.unsubscribe()

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon -- http::ws
cargo check -p visp-daemon
```

##### 📦 提交

`feat(daemon): implement WebSocket chat handler with EventHub integration`

---

### 任务 B：前端状态管理

#### 3b：ChatStore + composables

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | text_delta 消息追加到 streamingText |
| 2 | done 消息固化 streamingText 为 assistant Message 并清空 |
| 3 | tool_call 消息新增 ToolCall Message + 记录到 toolCalls map |
| 4 | tool_result 消息更新对应 ToolCall 的结果 |
| 5 | user_query 消息设置 pendingQuery，generating 保持 true |
| 6 | error 消息设置 error，generating = false |
| 7 | usage_info 消息累计 token 用量 |
| 8 | thinking_block 消息新增 thinking Message |
| 9 | 发送 user_input 后立即追加 User Message（乐观更新） |
| 10 | sendMessage 发送 WS user_input 消息 |
| 11 | sendCancel 发送 WS cancel 消息 |
| 12 | respondToQuery 发送 WS user_response 消息并清除 pendingQuery |

##### 🟢 绿 - 实现

- `src/stores/chat.ts`：Pinia store，定义 ChatStore 状态模型 + 状态转换逻辑
- `src/composables/useChat.ts`：封装 ChatStore 操作，连接 WebSocketClient 消息分发
- `src/composables/useChatStream.ts`：管理 WS 连接生命周期（连接、重连、join_session）
- `src/composables/useSessions.ts`：TanStack Query 封装的会话 CRUD
- `src/composables/useDaemon.ts`：health check 轮询
- `src/composables/useModels.ts`：模型列表 + 切换

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npx tsc --noEmit
```

##### 📦 提交

`feat(frontend): add ChatStore, composables, and WebSocket message dispatching`

---

### 任务 C：前端布局 + 会话列表

#### 3c：前端布局 + 会话列表 UI

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | AppLayout 渲染 sidebar + main 两栏布局 |
| 2 | SessionSidebar 显示会话列表 |
| 3 | 点击 "New Session" 触发创建会话 |
| 4 | 点击会话条目切换到该会话 |
| 5 | 会话条目显示 last_user_message 预览 |
| 6 | 会话条目显示 model_key |
| 7 | 空会话列表显示提示文案 |

##### 🟢 绿 - 实现

- `src/components/layout/AppLayout.vue`：sidebar + main 布局
- `src/pages/SessionPage.vue`：主页面，组合 timeline + composer
- `src/components/sidebar/SessionSidebar.vue`：会话列表
- `src/components/sidebar/SessionItem.vue`：单个会话条目
- `src/router.ts`：路由定义（/ -> 会话列表，/session/:id -> 聊天页）

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npm run build
```

##### 📦 提交

`feat(frontend): add app layout, session sidebar, and routing`

---

## Wave 4：集成联调（3 个串行任务）

### 4a：前端聊天 UI

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | 用户输入消息发送后，timeline 出现 User Message |
| 2 | 流式 text_delta 实时渲染，显示光标动画 |
| 3 | done 后 streaming text 固化为 assistant Message |
| 4 | Markdown 文本正确渲染（标题、列表、代码块） |
| 5 | 代码块语法高亮 |
| 6 | generating=true 时显示 loading 指示 |
| 7 | Cancel 按钮可点击，发送 cancel 消息 |
| 8 | 自动滚动到底部（新消息到达时） |

##### 🟢 绿 - 实现

- `src/components/chat/ChatTimeline.vue`：虚拟滚动消息列表
- `src/components/chat/UserMessage.vue`
- `src/components/chat/AssistantMessage.vue`：Markdown 渲染
- `src/components/chat/StreamingText.vue`：流式文本 + 光标动画
- `src/components/composer/MessageComposer.vue`：输入框 + 发送/取消按钮
- `src/composables/useAutoScroll.ts`
- `src/utils/markdown.ts`：markdown-it 配置 + highlight.js 集成

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npm run build
```

##### 📦 提交

`feat(frontend): add chat timeline, streaming text, markdown rendering, and composer`

---

### 4b：工具调用 + UserQuery + 模型切换

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | tool_call 消息渲染为可折叠块，显示工具名 + 参数 |
| 2 | tool_result 到达后内联显示在 tool_call 下方 |
| 3 | is_error=true 的 tool_result 用红色样式 |
| 4 | 等待结果时显示 loading 指示器 |
| 5 | user_query 弹出 Modal，显示 prompt + options |
| 6 | allow_other=true 时 Modal 显示 "Other" 输入框 |
| 7 | allow_other=false 时 Modal 不显示 "Other" |
| 8 | 选择选项后发送 user_response，Modal 关闭 |
| 9 | selected_index=-1 + text 发送自定义输入 |
| 10 | ModelSelector 显示 available_models 列表 |
| 11 | 选择模型后发送 config_update 消息 |
| 12 | status_update 消息渲染为状态行 |
| 13 | error 消息渲染为错误块 |
| 14 | usage_info 累计显示在用量徽章 |

##### 🟢 绿 - 实现

- `src/components/chat/ToolCallBlock.vue`：工具调用可折叠展示
- `src/components/chat/StatusLine.vue`
- `src/components/chat/ErrorBlock.vue`
- `src/components/chat/UsageBadge.vue`
- `src/components/UserQueryModal.vue`：Agent 提问弹窗
- `src/components/composer/ModelSelector.vue`：模型选择器

##### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npm run build
```

##### 📦 提交

`feat(frontend): add tool call rendering, user query modal, model selector, and status/error/usage UI`

---

### 4c：端到端集成测试

##### 🔴 红 - 测试

| # | 测试用例 |
|---|---------|
| 1 | 启动 daemon，浏览器打开前端，显示会话列表 |
| 2 | 创建新会话，切换到聊天页面 |
| 3 | 输入消息发送，看到流式 LLM 响应 |
| 4 | 工具调用和结果实时展示 |
| 5 | Agent 提问弹出 Modal，选择后继续 |
| 6 | 可取消正在运行的 agent loop |
| 7 | 可切换模型 |
| 8 | 可在会话间切换，查看历史消息 |
| 9 | Markdown 和代码块正确渲染 |
| 10 | WebSocket 断线自动重连 |
| 11 | CLI (gRPC) 和 Web (WS) 同时连接均正常工作 |

##### 🟢 绿 - 实现

- 修复联调中发现的问题
- 验证所有验收标准

##### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon
cd frontend && npm run build
# 手动端到端验证
```

##### 📦 提交

`test: end-to-end integration validation for visp web client MVP`

---

## Wave 并行策略

### Wave 1：基础搭建（3 并行）

```
任务 A (后端): 1a -> 1b
任务 B (前端): 1c
```

- 1a 和 1b 有依赖（1b 的 EventHub 需要 1a 的 AppState），串行
- 1c 完全独立，与 1a/1b 并行

### Wave 2：API 层（3 并行）

```
任务 A (后端): 2a
任务 B (后端): 2b  (依赖 1b 的 EventHub)
任务 C (前端): 2c  (依赖 1c 的脚手架)
```

- 2a 和 2b 都依赖 Wave 1，彼此独立可并行
- 2c 依赖 1c，与后端并行

### Wave 3：核心实现（3 并行）

```
任务 A (后端): 3a  (依赖 2a + 2b)
任务 B (前端): 3b  (依赖 2c)
任务 C (前端): 3c  (依赖 2c)
```

- 3a 依赖后端 API 完整
- 3b 和 3c 依赖前端 API 层，彼此独立可并行

### Wave 4：集成联调（串行）

```
4a -> 4b -> 4c
```

- 4a 依赖 3a + 3b + 3c 全部完成
- 4b 依赖 4a 的聊天 UI 基础
- 4c 依赖 4a + 4b

---

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|------|--------|---------|------|-----------|
| 1 | 3 | visp-daemon + frontend | 1a, 1b, 1c | 15 |
| 2 | 3 | visp-daemon + frontend | 2a, 2b, 2c | 22 |
| 3 | 3 | visp-daemon + frontend | 3a, 3b, 3c | 29 |
| 4 | 1 (串行) | frontend + 集成 | 4a, 4b, 4c | 33 |
| **总计** | | | | **99** |

---

## 备注

### 环境依赖

- Rust stable toolchain（rust-toolchain.toml 已指定）
- Node.js 18+ / npm
- 前端开发时 daemon 需同时运行（vite proxy 转发）

### 已知限制

- Phase 1 不支持子 Agent Tab（spawn_request 事件前端忽略）
- Phase 1 不支持文件浏览 / Diff 可视化
- WS 单连接模式，切换会话通过 join_session 消息
- CLI + Web 可同时连接，依赖 session 状态机防竞争（不加锁）

### 后续优化

- Phase 2：Tauri 桌面客户端打包
- Phase 2：子 Agent Tab 管理
- Phase 2：深色/浅色主题切换
- Phase 2：launcher 集成 `visp --web`
