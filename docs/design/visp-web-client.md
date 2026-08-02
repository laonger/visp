# visp Web Client 设计文档

## 1. 动机与目标

### 1.1 背景

visp 已有 TUI 前端（ratatui），通过 gRPC 双向流与 daemon 通信。README 架构图中已预留 Web 前端位置。现在要将其变为现实。

### 1.2 参考对象

OpenCode 的 `packages/app`：Vue/SolidJS + Vite + TailwindCSS + TanStack Query，通过 HTTP REST + SSE 与后端通信，虚拟滚动渲染消息时间线，Context Provider/Composables 管理全局状态。

### 1.3 设计目标

- **浏览器直接可用**：用户打开浏览器即可与 visp daemon 交互，无需安装 CLI
- **实时流式响应**：LLM 输出、工具调用过程实时展示，体验与 TUI 一致
- **多会话管理**：创建、切换、查看历史会话
- **模型切换**：在 Web 端切换 LLM 模型
- **工具审批交互**：Agent 发起 UserQuery 时，Web 端弹出选择/审批 UI

### 1.4 非目标（Phase 1 不做）

- 多用户认证 / 权限系统
- 文件浏览 / 代码编辑器
- Terminal 面板
- Diff 可视化
- 子 Agent Tab 管理（Phase 2）
- 移动端适配（Phase 2）

---

## 2. 整体架构

### 2.1 架构图

```
┌────────────────────────────┐  ┌────────────────────────────┐
│       浏览器 (Browser)      │  │    Tauri 桌面应用           │
│                             │  │  ┌────────────────────┐    │
│  ┌───────────────────────┐ │  │  │  Vue Frontend       │    │
│  │  Web Frontend (Vue 3) │ │  │  │  (webview)          │    │
│  │                       │ │  │  └─────────┬──────────┘    │
│  │  Session  Chat Timeline│ │  │            │ HTTP/WS       │
│  │  Sidebar  Composer     │ │  │  ┌─────────┴──────────┐    │
│  └───────────┬───────────┘ │  │  │ Tauri Rust Backend  │    │
│              │ HTTP/WS      │  │  │ (daemon lifecycle)  │    │
└──────────────┼──────────────┘  │  └─────────┬──────────┘    │
               │                  └────────────┼──────────────┘
               │                               │
               │         HTTP REST + WebSocket │
               └───────────┬───────────────────┘
                           │
┌──────────────────────────┼──────────────────────────────────┐
│                 visp-daemon                                  │
│                          │                                   │
│  ┌─────────┐  ┌─────────┐  ┌──────────┐  ┌──────────────┐  │
│  │ gRPC    │  │ HTTP/WS │  │ EventHub │  │ Orchestrator │  │
│  │ Server  │  │ Server  │──│ (broadcast)│  │              │  │
│  │ (tonic) │  │ (axum)  │  └──────────┘  └──────┬───────┘  │
│  └────┬────┘  └────┬────┘                       │           │
│       │            │                             │           │
│  ┌────┴────────────┴────────────────────────────┴──────┐    │
│  │  SessionManager · LLM · Tools · CodeGraph · Rules   │    │
│  └─────────────────────────────────────────────────────┘    │
└──────────────────────────────────────────────────────────────┘
```

前端代码一份，浏览器和 Tauri 复用同一套 Vue 代码。Tauri Rust 后端仅负责 daemon 子进程生命周期管理。

### 2.2 核心设计决策

#### 决策 1：daemon 直接提供 HTTP + WS 端点，不新增网关

**理由**：
- daemon 内部已持有 `SessionManager`、`Orchestrator`、`ToolRegistry` 等全部业务组件
- HTTP/WS handler 可直接调用这些内部 API，零额外序列化开销
- 避免网关层的 gRPC 转发 hop（WS JSON -> gRPC proto -> orchestrator）
- gRPC 端口保留给 CLI，新增 HTTP/WS 端口给 Web，两者共享同一进程内的业务逻辑

#### 决策 2：WebSocket 用于 Chat 流

**理由**：
- visp 的 Chat 是**双向流**：客户端需要发送 UserInput、Cancel、UserResponse、ConfigUpdate、JoinSession
- SSE 是单向的，支持取消/审批需额外 POST 配合，状态管理复杂
- WebSocket 天然双向，与 daemon 内部 orchestrator 的 mpsc channel 模型直接对应

#### 决策 3：前端选型 Vue 3

**理由**：
- Vue 3 Composition API + `<script setup>` 开发效率高
- 生态成熟：TanStack Query Vue、VueUse、@tanstack/vue-virtual 均有官方支持
- 响应式系统天然适合流式更新场景

---

## 3. daemon 改动设计

### 3.1 新增 HTTP/WS Server

在 `visp-daemon` 中新增 axum HTTP server，与现有 tonic gRPC server 并行运行。

```
crates/visp-daemon/src/
├── main.rs              # 改动：同时启动 gRPC + HTTP 两个 server
├── config.rs            # 改动：新增 http 监听地址配置
├── server.rs            # 不变：gRPC server 启动
├── service.rs           # 不变：gRPC service 实现
├── http/                # 新增：HTTP/WS 模块
│   ├── mod.rs           # axum router 定义 + server 启动
│   ├── state.rs         # AppState：共享 SessionManager / Orchestrator 等内部组件
│   ├── routes/
│   │   ├── sessions.rs  # REST: GET/POST/DELETE /api/sessions
│   │   ├── health.rs    # REST: GET /api/health
│   │   └── chat.rs      # WS: /api/chat (WebSocket 升级)
│   ├── ws/
│   │   ├── mod.rs
│   │   ├── protocol.rs  # WS JSON 消息协议定义 (serde 序列化)
│   │   └── handler.rs   # WS 连接生命周期 + 消息分发到 orchestrator
│   └── dto.rs           # JSON DTO 定义（Session/Model 等的 HTTP 响应格式）
```

### 3.2 共享内部组件

daemon 的 `main.rs` 当前在启动时创建 `SessionManager`、`Orchestrator`、`ToolRegistry`、`CodeGraph` 等组件，然后将它们传给 `CoderDaemonService`（gRPC）。

改动方式：将这些共享组件提取为 `AppState`，同时传给 gRPC service 和 axum router。

```
AppState {
    session_mgr: Arc<SessionManager>,
    client_tx: mpsc::Sender<ClientMessage>,           // 发给 orchestrator（多生产者，gRPC/WS 共用）
    cancel_tx: mpsc::Sender<CancelSignal>,             // 取消信号
    event_hub: Arc<EventHub>,                          // 事件广播分发器（问题 1 决策）
    pending_queries: Arc<Mutex<HashMap<String, oneshot::Sender<UserQueryResult>>>>,  // 共享路由表（问题 2 决策）
    model_configs: Vec<LlmModelConfig>,
    available_models: Vec<String>,
    model_config_keys: Vec<String>,
    default_llm_config: LlmConfig,
    codegraphs: CodeGraphMap,
    start_time: Instant,
}
```

gRPC service 和 HTTP handler 各自持有 `AppState` 的 clone，访问同一份内部状态。

**EventHub**（问题 1 决策）：
- 拥有唯一的 `mpsc::Receiver<AgentEventFrame>`（从 orchestrator 来）
- 后台 task 读取 frame，转为 `SerializableAgentEvent`（问题 5 决策），广播给所有 subscriber
- `subscribe() -> mpsc::Receiver<SerializableAgentEvent>`：gRPC chat() 和 WS handler 连接时调用
- UserQuery 事件：提取 oneshot::Sender 存入共享 `pending_queries`，广播不含 oneshot 的信息

**共享 pending_queries**（问题 2 决策）：
- `Arc<Mutex<HashMap<String, oneshot::Sender<UserQueryResult>>>>`
- 由 daemon main.rs 创建，传给 EventHub 和 gRPC/WS inbound task
- 不修改 visp-agent，orchestrator 内部的 `pending_queries` 保持不动（死代码）
- gRPC inbound task 和 WS inbound task 都从共享 `pending_queries` 取 oneshot 路由 UserResponse

### 3.3 HTTP REST API

| Method | Path | 功能 | 内部调用 |
|--------|------|------|----------|
| GET | `/api/health` | daemon 健康状态 | 直接返回版本/uptime |
| GET | `/api/sessions` | 会话列表 | `session_mgr.list()` |
| POST | `/api/sessions` | 创建会话 | `session_mgr.create()` |
| GET | `/api/sessions/:id` | 会话详情 | `session_mgr.get()` |
| DELETE | `/api/sessions/:id` | 删除会话 | `session_mgr.delete()` |

REST 响应体为 JSON。DTO 从内部类型转换，不需要经过 proto。

### 3.4 WebSocket Chat 协议

WS 端点 `/api/chat`：连接建立后，handler 向 EventHub 订阅获得专属 receiver，直接与 orchestrator 交互，不经过 gRPC。

**客户端 -> 服务端消息**：

| type | 字段 | 对应内部操作 |
|------|------|-------------|
| `user_input` | text, session_id, request_id | 发送到 orchestrator |
| `config_update` | session_id, config | 调用 session_mgr 更新配置 |
| `user_response` | query_id, selected_index, text | 路由到 pending query oneshot |
| `cancel` | - | 发送 cancel signal |
| `join_session` | session_id | 切换会话，返回历史 |

**服务端 -> 客户端消息**：

| type | 字段 | 来源 |
|------|------|------|
| `text_delta` | delta, session_id, agent_name | AgentEvent::TextDelta |
| `thinking_block` | content (JSON), session_id, agent_name | AgentEvent::ThinkingBlock |
| `tool_call` | call_id, tool_name, arguments, session_id, agent_name | AgentEvent::ToolCallRequest |
| `tool_result` | call_id, content, is_error, tool_name, session_id, agent_name | AgentEvent::ToolCallResult |
| `status_update` | message, session_id, agent_name, user_inputs, view_only | AgentEvent::StatusUpdate |
| `error` | code, message, session_id, agent_name | AgentEvent::Error |
| `usage_info` | input_tokens, output_tokens, tool_calls, cache_creation_input_tokens, cache_read_input_tokens, session_id | AgentEvent::UsageInfo |
| `user_query` | query_id, message, options, allow_other, session_id, agent_name | AgentEvent::UserQuery（oneshot 已由 EventHub 提取） |
| `spawn_request` | call_id, subagent_type, description, prompt, session_id, agent_name | AgentEvent::SpawnRequest（Phase 1 前端忽略） |
| `done` | session_id | AgentEvent::Done |

WS handler 将 `SerializableAgentEvent` 序列化为 JSON 推送给浏览器。

WS inbound task 处理两类需 daemon 层介入的消息（与 gRPC inbound task 逻辑一致）：

| 客户端消息 | WS inbound 处理 |
|-----------|----------------|
| `config_update` | 调用 `session_mgr.update_config()`，返回 StatusUpdate 成功/失败 |
| `join_session` | 调用 `build_replay_frames()`（问题 4 决策），将历史帧通过 WS 回放给客户端 |
| `user_input` | 通过 `client_tx` 转发给 orchestrator |
| `user_response` | 从共享 `pending_queries` 取 oneshot 发送 |
| `cancel` | 通过 `cancel_tx` 发送取消信号 |

### 3.5 WS 连接生命周期

```
浏览器                         visp-daemon (axum)
  │                                 │
  │── WS Connect /api/chat ────────►│
  │                                 │── event_hub.subscribe() 获得专属 receiver
  │◄── WS Open ─────────────────────│
  │                                 │
  │── user_input (JSON) ───────────►│
  │                                 │── client_tx.send() 转发到 orchestrator
  │                                 │
  │                                 │◄── EventHub 广播 SerializableAgentEvent::TextDelta
  │◄── text_delta (JSON) ───────────│
  │                                 │◄── EventHub 广播 SerializableAgentEvent::ToolCallRequest
  │◄── tool_call (JSON) ────────────│
  │                                 │◄── EventHub 广播 SerializableAgentEvent::Done
  │◄── done (JSON) ─────────────────│
  │                                 │
  │── WS Close ────────────────────►│
  │                                 │── event_hub.unsubscribe() 注销，清理资源
```

### 3.6 配置变更

`DaemonSection` 新增 `http_listen_addr` 字段：

```toml
[daemon]
listen_addr = "127.0.0.1:50051"      # gRPC 端口（现有）
http_listen_addr = "127.0.0.1:8080"  # HTTP/WS 端口（新增）
```

未配置时默认 `127.0.0.1:8080`。

### 3.7 前端部署方式

daemon **不 serve 静态文件**，只提供 API（HTTP REST + WebSocket）。前端完全独立部署。

- **开发模式**：前端 `vite dev` 独立运行在 5173 端口，通过 Vite proxy 转发 `/api/*` 到 daemon
- **生产模式（浏览器）**：前端 `vite build` 后用任意静态服务器（nginx / Caddy）部署，指向 daemon 的 HTTP/WS 端口
- **生产模式（Tauri 桌面）**：Tauri 自动打包前端，通过 HTTP/WS 连接本地 daemon

### 3.8 Tauri 桌面客户端路径

Phase 2 将 Web client 套上 Tauri 壳成为桌面应用，前端代码零改动：

- Tauri Rust 后端负责启动/停止 visp-daemon 子进程（sidecar 模式）
- Tauri webview 加载同一套 Vue 前端
- 前端通过 `fetch()` + `WebSocket` 连 `localhost:8080`，与浏览器版完全一致
- daemon 不感知前端是浏览器还是 Tauri

---

## 4. 前端设计

### 4.1 技术栈

| 组件 | 选型 | 理由 |
|------|------|------|
| 框架 | Vue 3 (Composition API) | 用户指定 |
| 构建 | Vite | Vue 官方推荐，快速 HMR |
| 样式 | TailwindCSS | 用户指定 |
| 服务端状态 | TanStack Query (Vue) | 用户指定，session 列表缓存、mutations |
| 虚拟滚动 | @tanstack/vue-virtual | 长消息列表性能 |
| Markdown | `markdown-it` + `highlight.js` | 流式 Markdown 渲染 + 代码高亮 |
| 路由 | Vue Router | Vue 生态标准路由 |
| WebSocket | 原生 WebSocket API | 无需额外依赖 |

### 4.2 目录结构

```
frontend/
├── package.json
├── vite.config.ts
├── tailwind.config.ts
├── tsconfig.json
├── index.html
└── src/
    ├── main.ts                  # 入口：createApp + 插件挂载
    ├── App.vue                  # 根组件
    ├── index.css                # Tailwind 入口
    ├── api/
    │   ├── client.ts            # HTTP REST 客户端（fetch 封装）
    │   ├── types.ts             # TypeScript 类型定义
    │   └── websocket.ts         # WebSocket 客户端类
    ├── composables/
    │   ├── useDaemon.ts         # daemon 连接状态、health check
    │   ├── useSessions.ts       # 会话列表 CRUD（TanStack Query）
    │   ├── useChat.ts           # 聊天状态管理（核心 composable）
    │   ├── useChatStream.ts     # WS 连接 + 消息分发
    │   ├── useModels.ts         # 模型列表 + 切换
    │   └── useAutoScroll.ts     # 自动滚动到底部
    ├── components/
    │   ├── layout/
    │   │   └── AppLayout.vue    # 主布局（sidebar + main）
    │   ├── sidebar/
    │   │   ├── SessionSidebar.vue   # 会话列表侧边栏
    │   │   └── SessionItem.vue      # 单个会话条目
    │   ├── chat/
    │   │   ├── ChatTimeline.vue     # 消息时间线（虚拟滚动）
    │   │   ├── UserMessage.vue      # 用户消息
    │   │   ├── AssistantMessage.vue # 助手消息（Markdown 渲染）
    │   │   ├── StreamingText.vue    # 流式文本（含光标动画）
    │   │   ├── ToolCallBlock.vue    # 工具调用（可折叠）
    │   │   ├── StatusLine.vue       # 状态更新行
    │   │   ├── ErrorBlock.vue       # 错误展示
    │   │   └── UsageBadge.vue       # Token 用量徽章
    │   ├── composer/
    │   │   ├── MessageComposer.vue  # 输入框 + 发送/取消
    │   │   └── ModelSelector.vue    # 模型选择器
    │   └── UserQueryModal.vue       # Agent 提问弹窗
    ├── stores/
    │   └── chat.ts               # Pinia store：聊天状态（消息流、工具调用等）
    └── utils/
        ├── markdown.ts           # markdown-it 实例配置
        └── format.ts             # 格式化工具
```

### 4.3 状态模型

#### ChatStore (Pinia)

```
ChatStore {
  messages: Message[]              // 完整消息列表，按序排列
  streamingText: string            // 当前正在流式生成的文本
  streamingAgentName: string       // 当前流式输出的 agent 名称
  generating: boolean              // agent loop 是否运行中
  toolCalls: Map<call_id, ToolCallState>  // 工具调用状态追踪
  pendingQuery: UserQuery | null   // 待回答的 Agent 提问
  usage: UsageAccumulator          // 累计 token 用量
  error: string | null
}

Message {
  id: number
  type: 'user' | 'assistant' | 'thinking' | 'tool_call' | 'tool_result' | 'status' | 'error' | 'usage'
  content: string
  callId?: string
  toolName?: string
  toolResult?: string
  toolError?: boolean
  agentName?: string
  timestamp: number
}
```

状态转换规则：
- `text_delta`：`streamingText += delta`；当 `done` 或下一条 `user_input` 时，将 `streamingText` 固化为一条 assistant Message 并清空
- `tool_call`：新增 `Message(type='tool_call')` + 在 `toolCalls` map 中记录
- `tool_result`：找到 `call_id` 对应的 Message，更新 `toolResult` 和 `toolError`
- `user_query`：设置 `pendingQuery`，阻塞 composer
- `done`：`generating = false`，固化 streaming text
- `error`：设置 `error`，`generating = false`

---

## 5. 数据流设计

### 5.1 会话管理流

```
用户点击 "New Session"
  │
  ├── useSessions().createSession({ project_path })
  │     └── POST /api/sessions
  │         └── daemon: session_mgr.create()
  │             └── 返回 Session JSON
  │
  ├── TanStack Query 更新 session list cache
  ├── 路由切换到新 session
  └── useChatStream() 发送 join_session
```

### 5.2 聊天消息流

```
用户在 Composer 输入文本，点击发送
  │
  ├── useChat().sendMessage(text)
  │     └── WS 发送: { type: "user_input", text, session_id, request_id }
  │
  ├── ChatStore 立即追加 User Message（乐观更新）
  │
  ├── WS 接收服务端消息，按 type 分发到 ChatStore：
  │   ├── text_delta  -> 追加到 streamingText
  │   ├── tool_call   -> 新增 ToolCall Message
  │   ├── tool_result -> 更新对应 ToolCall 的结果
  │   ├── status_update -> 新增 Status Message / 恢复历史
  │   ├── error       -> 设置 error 状态
  │   ├── usage_info  -> 累计 token 用量
  │   ├── user_query  -> 设置 pendingQuery
  │   └── done        -> 固化 streaming text，generating = false
  │
  └── 用户可随时点击 Cancel 发送 { type: "cancel" }
```

### 5.3 WebSocket 连接管理

**策略**：单连接模式，一个 WebSocket 承载当前活跃会话的 chat 流。

- 页面加载时建立连接
- 切换会话时发送 `join_session`（不重建连接）
- 连接断开时自动重连（指数退避，3 次重试）
- 重连后发送 `join_session` 恢复当前会话状态

---

## 6. 关键交互设计

### 6.1 流式文本渲染

- `text_delta` 到达时追加到 `streamingText`
- 使用 `markdown-it` 实时渲染 Markdown
- 流式过程中显示光标闪烁动画
- `done` 时固化为最终 Message

### 6.2 工具调用展示

- ToolCall 消息显示工具名 + 参数（可折叠/展开）
- 等待结果时显示 loading 指示器
- ToolResult 到达后内联显示在 ToolCall 下方
- `is_error = true` 时用红色样式标注

### 6.3 UserQuery 交互

当收到 `user_query` 消息时：
- 弹出 Modal，显示 prompt 和 options
- 用户选择后发送 `user_response` 消息
- `selected_index = -1` + text 表示用户自定义输入
- Modal 关闭，composer 恢复可用

### 6.4 模型切换

- 顶部或侧边栏显示当前模型
- 点击弹出模型选择器（从 `session.available_models` 获取）
- 选择后发送 `config_update` 消息
- 仅 Idle 状态可切换

---

## 7. 技术选型汇总

### 7.1 daemon 端新增依赖

| 组件 | 选型 | 理由 |
|------|------|------|
| HTTP/WS 框架 | `axum` | Rust 生态主流，tokio 原生集成 |
| WebSocket | `axum::extract::ws` | axum 内置 |
| JSON | `serde` / `serde_json` | 已在依赖中 |
| CORS | `tower-http::cors` | 前端独立部署，跨域必须 |

### 7.2 前端

| 组件 | 选型 |
|------|------|
| 框架 | Vue 3 |
| 构建 | Vite |
| 样式 | TailwindCSS |
| 服务端状态 | @tanstack/vue-query |
| 虚拟滚动 | @tanstack/vue-virtual |
| Markdown | markdown-it + highlight.js |
| 路由 | Vue Router |
| 状态管理 | Pinia |

---

## 8. daemon 改动影响分析

### 8.1 需要改动的现有文件

| 文件 | 改动 | 风险 |
|------|------|------|
| `main.rs` | 增加 HTTP server 启动，提取 AppState，创建 EventHub 和共享 pending_queries | 中 - 需要重构组件初始化流程 |
| `config.rs` | 增加 `http_listen_addr` 配置 | 低 |
| `service.rs` (gRPC) | `chat()` 从 `.take()` receiver 改为 `event_hub.subscribe()` | 中 - gRPC chat() 出站逻辑变更 |
| `Cargo.toml` | 增加 axum、tower-http 依赖 | 低 |

### 8.2 不受影响

| 模块 | 理由 |
|------|------|
| `visp-proto` | 不改 proto 定义 |
| `visp-cli` | 不变 |
| `visp-core` | 不变 |
| `visp-agent` | 不变（orchestrator 内部 pending_queries 保持不动，为死代码） |
| `visp-tools` | 不变 |

### 8.3 新增文件

全部在 `crates/visp-daemon/src/http/` 目录下，不与现有代码冲突。

---

## 9. 验收标准

### Phase 1 - MVP

1. ✅ 浏览器打开 visp-daemon HTTP 端口，显示会话列表
2. ✅ 可创建新会话（指定 project_path）
3. ✅ 在 Composer 输入消息，点击发送，看到流式 LLM 响应
4. ✅ 工具调用和结果实时展示（可折叠）
5. ✅ Agent 提问时弹出 Modal，可选择或自定义输入
6. ✅ 可取消正在运行的 agent loop
7. ✅ 可切换模型
8. ✅ 可在会话间切换，查看历史消息
9. ✅ Markdown 和代码块正确渲染
10. ✅ WebSocket 断线自动重连

### Phase 2 - 增强

- Tauri 桌面客户端打包
- 子 Agent Tab 管理
- 文件浏览 / Diff 可视化
- 会话搜索
- 响应式布局 / 移动端
- 深色 / 浅色主题切换
- launcher 集成 `visp --web`

---

## 10. 系统性反思

### 10.1 反思维度

按以下维度审查设计：类型完整性、数据流缺口、交互边界、错误路径、实现可行性。

---

### 10.2 问题总览

🔴 **阻塞问题**：

1. **orchestrator 事件流单消费者冲突** — `orchestrator_grpc_rx` 是 `Mutex<Option<Receiver>>`，gRPC service 在 `chat()` 中 `.take()` 拿走 receiver，只能有一个消费者。如果 Web WS 也需要消费 `AgentEventFrame`，要么抢走 CLI 的 receiver，要么拿不到。-> 需引入事件广播机制。

2. **UserQuery 的 oneshot::Sender 无法跨消费者路由** — `AgentEvent::UserQuery` 携带 `oneshot::Sender<UserQueryResult>`，当前由 gRPC 的 outbound task 拦截后存入 `pending_queries` HashMap，等 CLI 的 inbound task 通过 `UserResponse` 路由回去。如果 WS 和 gRPC 各有独立的 `pending_queries`，来自 WS 的 UserQuery 被 gRPC 消费者拿到时，WS 端的 UserResponse 无法路由到正确的 oneshot sender。-> 需要将 pending_queries 提升为共享状态。

3. **client_tx 单通道竞争** — `client_tx: mpsc::Sender<ClientMessage>` 是发给 orchestrator 的唯一通道，CLI 和 Web 同时发送 UserInput/Cancel 等消息时虽然 mpsc 支持多生产者，但 `JoinSession` 等消息会触发 orchestrator 内部状态切换，两个前端同时操作可能导致会话状态混乱。-> 需明确同时连接的并发模型。

🟡 **重要问题**：

4. **会话历史回放逻辑重复** — gRPC `chat()` 中的 `JoinSession` 处理包含完整的会话历史回放（replay 逐条 message、子 session BFS 遍历等，约 100 行逻辑）。WS handler 需要同样的历史回放能力，不应复制这段逻辑。-> 需提取为共享函数。

5. **AgentEventFrame → JSON 序列化缺少 UserQuery 的 respond 字段** — `AgentEvent::UserQuery` 包含 `oneshot::Sender`，不可序列化。当前 gRPC service 特殊处理了 UserQuery（拦截 respond，提取 query_id/options/allow_other 发给 CLI）。WS handler 需要相同的特殊处理逻辑，不能简单 `serde_json::to_string`。-> 需在 WS outbound task 中复用 gRPC service 的 UserQuery 处理模式。

6. **静态文件嵌入 vs 外部路径** — 设计中提到 `rust-embed` 或 `include_dir!`，但未确定。`rust-embed` 在 debug 模式从磁盘读、release 模式嵌入，更适合开发迭代。-> 需确定选型。

🟢 **次要问题**：

7. **thinking_block 事件未在 WS 协议中定义** — `AgentEvent::ThinkingBlock(serde_json::Value)` 存在于内部类型中，但 WS 协议消息类型只列了 text_delta/tool_call 等，遗漏了 thinking block。-> 需补充。

8. **spawn_request 事件未在 WS 协议中定义** — `AgentEvent::SpawnRequest` 用于子 agent 生成，Phase 1 不做子 agent Tab，但事件仍会到达。-> WS 协议需定义或忽略。

9. **allow_other 字段未传递到前端** — proto `UserQuery` 有 `allow_other` 字段，WS 协议的 `user_query` 消息和前端 Modal 设计未提及是否禁用 "Other" 自定义输入。-> 需补充。

---

### 10.3 逐一讨论

#### 问题 1：orchestrator 事件流单消费者冲突

**决策：方案 B - Event Hub 广播分发器**

在 daemon 内部引入 `EventHub`，拥有唯一的 `mpsc::Receiver<AgentEventFrame>`，后台 task 持续读取并广播给所有注册的前端连接。

```
Orchestrator
  └─ grpc_tx (mpsc::Sender)
       └─ EventHub (owns receiver, background task)
            │  读取 AgentEventFrame，按事件类型处理：
            │  - 普通事件：clone 可序列化信息，广播给所有 subscriber
            │  - UserQuery：提取 oneshot::Sender 存入共享 pending_queries，
            │               广播不含 oneshot 的 UserQuery 信息给所有 subscriber
            │
            ├─ gRPC connection  -> mpsc::Sender<SerializableAgentEvent>  (subscribe 时获得)
            └─ WS connection    -> mpsc::Sender<SerializableAgentEvent>  (subscribe 时获得)
```

EventHub 设计要点：
- `subscribe() -> mpsc::Receiver<SerializableAgentEvent>`：gRPC chat() 和 WS handler 连接时调用，获得各自的接收端
- `unsubscribe(conn_id)`：连接断开时调用
- UserQuery 的 `oneshot::Sender` 由 EventHub 提取后存入共享 `pending_queries: Arc<Mutex<HashMap<String, oneshot::Sender>>>`
- `pending_queries` 被 gRPC inbound task 和 WS inbound task 共享，任一前端的 UserResponse 都能路由

gRPC service `chat()` 改动：
- 改前：`self.orchestrator_grpc_rx.lock().unwrap().take()` 直接拿走 receiver
- 改后：`self.event_hub.subscribe().await` 获得连接专属的 receiver

**不侵入 visp-agent / visp-core**，所有改动限制在 daemon 内部。

---

#### 问题 2：UserQuery 的 oneshot::Sender 跨消费者路由

**决策：方案 2a（修正）- daemon 层共享 pending_queries，不改 visp-agent**

经代码追踪，`AgentEvent::UserQuery` 通过 `grpc_tx` 发出（`orchestrator.rs:489-494` 转发 task），daemon 的 outbound task 拦截后存入 daemon 层 `pending_queries`。orchestrator 内部的 `pending_queries`（`orchestrator.rs:128`）在这条路径上是死代码--UserQuery 从未通过 `global_rx` 到达 orchestrator。

因此**不需要修改 visp-agent**，只需在 daemon 层使用共享 `pending_queries`：

```
Arc<Mutex<HashMap<String, oneshot::Sender<UserQueryResult>>>>
```

- 由 daemon main.rs 创建，传给 EventHub 和 gRPC/WS inbound task
- EventHub 拦截 UserQuery 时存入 oneshot
- gRPC/WS inbound task 收到 UserResponse 时取出 oneshot 发送
- orchestrator 内部的 `pending_queries` 保持不动（死代码，不修改）

---

#### 问题 3：client_tx 单通道竞争

**决策：方案 3a - 不额外加锁，依赖 session 状态自然防护**

mpsc 天然支持多生产者，通道本身无问题。语义竞争风险通过 session 状态机自然防护：

| 消息类型 | 防护机制 | 风险 |
|----------|----------|------|
| UserInput | orchestrator 检查 session status（非 Idle 不启动新 loop） | ✅ 低 |
| Cancel | 幂等操作，多次无副作用 | ✅ 无 |
| UserQueryResponse | oneshot 单次消费，第二次找不到 query_id 自然丢弃 | ✅ 无 |
| JoinSession | 连接级回放，不改变 orchestrator 全局状态 | ✅ 无 |
| ConfigUpdate | 要求 Idle 状态；TOCTOU 窗口极小（用户手动操作间隔远大于代码执行） | ⚠️ 可接受 |

Phase 1 单用户场景下 CLI + Web 同时操作同一 session 的概率极低。Phase 2 如需可再补 per-session 写锁。

---

#### 问题 4：会话历史回放逻辑重复

**决策：方案 4a - 提取为 `Vec<AgentEventFrame>` 构建函数**

gRPC `chat()` 中 `JoinSession` 的约 100 行历史回放逻辑（`service.rs:760-920`）提取为共享函数：

```
fn build_replay_frames(session_mgr: &SessionManager, session_id: &str) 
    -> (Vec<AgentEventFrame>, Vec<String>)  // frames + user_inputs
```

- gRPC outbound task：把 frames 转成 `proto::ServerMessage` 发送
- WS outbound task：把 frames 转成 JSON 发送

回放逻辑只写一份，序列化各做各的。`AgentEventFrame` 已有定义，不引入新中间类型。

---

#### 问题 5：AgentEventFrame -> JSON 序列化缺少 UserQuery 的 respond 字段

**决策：引入 SerializableAgentEvent 中间类型**

问题 1/2 决策的实现细节。EventHub 统一拦截 `AgentEvent::UserQuery`，提取 `oneshot::Sender` 存入共享 `pending_queries`，广播不含 oneshot 的可序列化事件。

daemon 内部定义可序列化中间类型，直接包含 session_id 和 agent_name 字段：

```
struct SerializableAgentEvent {
    session_id: String,
    agent_name: String,
    parent_session_id: Option<String>,
    parent_session_name: Option<String>,
    event: SerializableEvent,
}

enum SerializableEvent {
    TextDelta(String),
    ThinkingBlock(serde_json::Value),
    UsageInfo { input_tokens, output_tokens, tool_calls, cache_creation_input_tokens, cache_read_input_tokens },
    ToolCallRequest { call_id, tool_name, arguments },
    ToolCallResult { call_id, tool_name, content, is_error },
    StatusUpdate(String),
    Error { code, message },
    UserQuery { query_id, message, options, allow_other },  // 无 oneshot
    SpawnRequest { call_id, subagent_type, description, prompt },  // Phase 1 透传，前端忽略
    Done,
}
```

EventHub 转换逻辑：
- `AgentEvent::UserQuery { respond, .. }` -> 提取 respond 存入 pending_queries，转为 `SerializableAgentEvent::UserQuery`
- 其他 variant 1:1 转换

gRPC outbound：`SerializableAgentEvent` -> `proto::ServerMessage`
WS outbound：`SerializableAgentEvent` -> JSON

---

#### 问题 6：静态文件嵌入 vs 外部路径

**决策：方案 C - daemon 不 serve 静态文件，前端完全独立部署**

daemon 纯做 API（HTTP REST + WebSocket），不嵌入也不 serve 前端文件。

- 开发模式：前端 `vite dev` 独立运行，Vite proxy 转发 `/api/*` 到 daemon
- 生产模式（浏览器）：前端 `vite build` 后用任意静态服务器部署
- 生产模式（Tauri 桌面）：Tauri 自动打包前端，HTTP/WS 连接本地 daemon

移除 rust-embed / include_dir 相关依赖。CORS 从"开发模式才需要"变为"始终需要"（前端独立部署跨域）。

---

#### 问题 7：thinking_block 事件未在 WS 协议中定义

**决策：补充 thinking_block 消息类型**

WS 协议新增 `thinking_block` 消息，前端用折叠面板展示思考过程。

```json
{"type": "thinking_block", "content": {...}, "session_id": "...", "agent_name": ""}
```

`SerializableAgentEvent` 中已包含 `ThinkingBlock(serde_json::Value)`（问题 5 已列出）。

---

#### 问题 8：spawn_request 事件未在 WS 协议中定义

**决策：WS 协议定义 spawn_request，前端 Phase 1 忽略**

`SerializableAgentEvent` 中包含 `SpawnRequest`（问题 5 已列出）。WS 协议定义该消息类型，前端 Phase 1 收到时不渲染，Phase 2 再实现子 Agent Tab 展示。

---

#### 问题 9：allow_other 字段未传递到前端

**决策：WS user_query 消息包含 allow_other，前端 Modal 据此控制**

WS `user_query` 消息包含 `allow_other` 字段：

```json
{"type": "user_query", "query_id": "...", "message": "...", "options": [...], "allow_other": true, "session_id": "...", "agent_name": ""}
```

前端 Modal 根据 `allow_other` 决定是否显示 "Other" 自定义输入框。
