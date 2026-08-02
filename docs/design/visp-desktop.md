# visp-desktop 设计文档

## 1. 动机与目标

### 1.1 背景

visp 已有 Web 前端（Vue 3 + Vite），通过 HTTP REST + WebSocket 与 `visp-daemon` 通信。当前用户需要手动启动 daemon 进程，再在浏览器中打开页面。`visp-desktop` 的目标是将其打包为桌面应用，提供一键启动的本地体验。

### 1.2 设计目标

- **零配置启动**：用户双击应用即用，Tauri 后端自动启动 daemon 进程，前端通过内嵌 HTTP/WS 通信
- **复用现有前端**：直接打包 `frontend/` 目录的 Vue 应用，不重写 UI
- **复用现有 daemon**：以子进程方式启动 `visp-daemon` 二进制，不改变 daemon 的代码结构
- **进程生命周期管理**：应用关闭时优雅终止 daemon
- **跨平台**：macOS / Windows / Linux

### 1.3 非目标

- 自动更新 / 签名 / 公证（后续迭代）
- 系统托盘 / 全局快捷键（后续迭代）

> **注**：daemon 需新增 `--http-addr` 命令行参数解析（当前仅支持 `VISP_LISTEN_ADDR` 环境变量覆盖 gRPC 地址，HTTP 地址无外部覆盖入口）。这是补全 daemon 本就该有的功能，不属于"为桌面适配修改 daemon"。

---

## 2. 整体架构

### 2.1 架构图

```
┌─────────────────────────────────────────────┐
│              visp-desktop (Tauri)             │
│                                               │
│  ┌─────────────────────────────────────────┐ │
│  │           WebView (Chromium)             │ │
│  │                                         │ │
│  │   Vue 3 Frontend (from frontend/)       │ │
│  │   - HTTP REST -> 127.0.0.1:{port}/api    │ │
│  │   - WebSocket -> 127.0.0.1:{port}/api/chat│ │
│  └──────────────┬──────────────────────────┘ │
│                 │                              │
│  ┌──────────────┴──────────────────────────┐ │
│  │         Tauri Rust Backend               │ │
│  │                                         │ │
│  │   1. 启动时: spawn visp-daemon 子进程    │ │
│  │   2. 就绪检查: 轮询 /api/health          │ │
│  │   3. 就绪后: 加载前端页面               │ │
│  │   4. 关闭时: 终止 daemon 子进程          │ │
│  └─────────────────────────────────────────┘ │
└───────────────────────────────────────────────┘
                        │
                        │ spawn (子进程)
                        ▼
┌───────────────────────────────────────────────┐
│              visp-daemon (子进程)              │
│                                               │
│   HTTP/WS Server (axum) on 127.0.0.1:{port}  │
│   Orchestrator / SessionManager / EventHub    │
└───────────────────────────────────────────────┘
```

### 2.2 核心设计决策

**决策 1：子进程模式 vs 嵌入模式**

| 方案 | 优点 | 缺点 |
|------|------|------|
| 子进程模式（选定） | daemon 代码零改动；崩溃隔离；可独立调试 | 需管理进程生命周期；需处理端口分配 |
| 嵌入模式（把 daemon 逻辑编译进 Tauri） | 无进程管理；延迟更低 | 需重构 daemon main 为 lib；耦合度高；调试困难 |

选择**子进程模式**：daemon 保持独立二进制，Tauri 后端负责 spawn 和管理。这样 daemon 代码零改动，且未来 CLI / Web / Desktop 三端共享同一个 daemon。

**决策 2：端口分配策略**

daemon 需要监听一个端口。策略：
- 优先尝试配置文件指定的端口（默认 8080）
- 若被占用，自动递增尝试 8081, 8082, ... 直到找到可用端口
- 找到后通过命令行参数 `--http-addr 127.0.0.1:{port}` 传给 daemon
- daemon 需新增 `--http-addr` 参数解析（当前仅支持 `VISP_LISTEN_ADDR` 环境变量覆盖 gRPC 地址，HTTP 地址无外部覆盖入口）
- Tauri 后端将该端口注入前端页面（通过 Tauri 命令）

> **TOCTOU 竞态**：Tauri 侧 `find_available_port` 绑定后释放、daemon 再绑定，存在毫秒级竞态窗口。本地单用户场景下实际发生概率极低，接受此风险，不做额外处理。

**决策 3：前端通信地址注入**

前端当前硬编码 `/api` 相对路径，依赖 Vite dev proxy 或同源部署。桌面场景下需要改为绝对地址 `http://127.0.0.1:{port}/api`。

方案：前端启动时调用 Tauri 命令 `get_server_url()` 获取后端地址，动态设置 API base 和 WS URL。通过一个初始化模块统一处理，不改动各组件代码。

---

## 3. 模块设计

### 3.1 Crate 结构

```
crates/visp-desktop/
├── Cargo.toml
├── tauri.conf.json
├── build.rs
├── icons/                    # 应用图标
└── src/
    ├── main.rs               # Tauri 入口，注册命令 + 管理生命周期
    ├── daemon.rs             # daemon 子进程管理（spawn / health check / kill）
    └── port.rs               # 端口分配逻辑
```

### 3.2 各模块职责

#### `main.rs` - Tauri 应用入口

职责：
- 注册 Tauri 命令（`get_server_url`）
- 在 `setup` 钩子中启动 daemon 子进程
- 在 `on_window_event` 中处理关闭时终止 daemon
- 构建并显示主窗口

Tauri 命令 `get_server_url`：
- 返回 `http://127.0.0.1:{port}` 字符串
- 前端在初始化时调用此命令获取 daemon 地址

#### `daemon.rs` - 子进程管理

职责：
- `spawn_daemon(port) -> Child`：启动 daemon 二进制，传入 `--http-addr` 参数
- `wait_for_ready(url, timeout) -> bool`：轮询 `/api/health` 直到就绪或超时
- `kill_daemon(child)`：终止子进程（平台差异，见 §6.2）

**daemon 二进制定位**：
- **开发模式**（`cfg!(debug_assertions)`）：相对于 `CARGO_MANIFEST_DIR`（编译时确定）向上查找 workspace 根目录的 `target/debug/visp-daemon`
- **生产模式**：构建时将 daemon 二进制复制到 `crates/visp-desktop/binaries/`，在 `tauri.conf.json` 的 `bundle.resources` 中声明。运行时通过 Tauri 的 `resource_dir()` API 定位。macOS .app bundle 的平台差异由 Tauri 统一处理。

**工作目录**：设置为用户当前目录（daemon 依赖 cwd 加载配置和 `.visp/` 目录）

**stdout/stderr 处理**：
- 开发模式：继承 Tauri 进程的 stdout/stderr，直接输出到终端
- 生产模式：重定向到日志文件，路径为 Tauri 的 `app_log_dir/visp-daemon.log`

#### `port.rs` - 端口分配

职责：
- `find_available_port(start) -> u16`：从指定端口开始尝试绑定，返回第一个可用端口

---

## 4. 前端改动

### 4.1 通信地址注入

新增 `frontend/src/api/config.ts`：

- 导出 `API_BASE` 和 `WS_BASE` 两个变量
- 默认值为相对路径 `/api` 和同源 WS（保持浏览器模式兼容）
- 提供 `initServerUrl(url: string)` 函数，桌面模式下调用此函数设置绝对地址

改动 `frontend/src/api/client.ts`：
- `API_BASE` 从 `config.ts` 导入

改动 `frontend/src/api/websocket.ts`：
- `WebSocketClient` 构造函数默认 URL 从 `config.ts` 导入

改动 `frontend/src/main.ts`：
- 检测 Tauri 环境（`window.__TAURI_INTERNALS__`）
- 若在 Tauri 中，通过 `@tauri-apps/api` 的 `invoke` 调用 `get_server_url` 命令获取地址，调用 `initServerUrl` 后再挂载 Vue app
- 若在浏览器中，直接挂载（保持现有行为）

### 4.2 依赖变更

`frontend/package.json` 的 `dependencies` 新增 `@tauri-apps/api`。

### 4.3 改动范围

| 文件 | 改动 |
|------|------|
| `frontend/src/api/config.ts` | 新增，通信地址管理 |
| `frontend/src/api/client.ts` | `API_BASE` 改为从 config.ts 导入 |
| `frontend/src/api/websocket.ts` | 默认 URL 改为从 config.ts 导入 |
| `frontend/src/main.ts` | 添加 Tauri 环境检测 + 异步初始化 |
| `frontend/package.json` | 添加 `@tauri-apps/api` 依赖 |

---

## 5. Tauri 配置

### 5.1 `tauri.conf.json` 关键配置

- `build.frontendDist`：指向 `../../frontend/dist`（Vite 构建产物）
- `build.devUrl`：指向 `http://localhost:5173`（Vite dev server）
- `app.window`：主窗口标题 "visp"，默认尺寸 1200x800
- `app.security.csp`：显式配置，允许连接 `http://127.0.0.1:*` 和 `ws://127.0.0.1:*`：
  ```
  default-src 'self';
  connect-src 'self' http://127.0.0.1:* ws://127.0.0.1:*;
  style-src 'self' 'unsafe-inline';
  ```
  `'unsafe-inline'` 用于 style 是因为 Vue 和 TailwindCSS 会注入内联样式。
- `bundle`：配置 macOS (dmg)、Windows (nsis)、Linux (deb/appimage)
- `bundle.resources`：声明 `binaries/visp-daemon`（生产模式打包 daemon 二进制）

### 5.2 构建流程

**开发模式**：
1. `cargo build -p visp-daemon`（确保 daemon 二进制存在）
2. `cd frontend && npm run dev`（启动 Vite dev server）
3. `cargo tauri dev`（Tauri 连接 Vite dev server，同时启动 Tauri 后端）

**生产构建**：
1. `cd frontend && npm run build`（构建前端到 `frontend/dist`）
2. 复制 `visp-daemon` 二进制到 `crates/visp-desktop/binaries/`
3. `cargo tauri build`（Tauri 编译 Rust 后端 + 打包前端 + 生成安装包）

---

## 6. 进程生命周期

### 6.1 启动流程

```
Tauri 启动
  -> setup 钩子
    -> find_available_port(8080) -> port
    -> spawn_daemon(port) -> child process
    -> wait_for_ready("http://127.0.0.1:{port}/api/health", 10s)
      -> 就绪: 显示窗口，加载前端页面
      -> 超时: 显示错误对话框，退出
```

### 6.2 关闭流程（平台差异）

**Unix**（macOS/Linux）：
```
用户关闭窗口
  -> on_window_event(CloseRequested)
    -> 发送 SIGTERM
    -> 等待 5s
    -> 若仍存活，发送 SIGKILL
    -> 退出应用
```

**Windows**：
```
用户关闭窗口
  -> on_window_event(CloseRequested)
    -> taskkill /PID {pid} /T /F（树形终止所有子进程）
    -> 退出应用
```

Windows 不做两步流程，因为 Windows 上没有信号处理机制，daemon 无法响应 SIGTERM。

### 6.3 异常处理

| 场景 | 处理 |
|------|------|
| daemon 二进制不存在 | 启动时检查路径，显示错误对话框后退出 |
| 端口分配失败（8080-8090 全占用） | 显示错误对话框后退出 |
| daemon 启动后 health check 超时 | 显示错误对话框，附带 daemon stderr 日志 |
| daemon 运行中崩溃 | 前端 WS 断开后重连失败，显示"连接已断开"提示 |
| 应用被 force quit | OS 自动回收子进程（macOS/Linux），Windows 需在 `before_exit` 中 taskkill |

---

## 7. daemon 改动

### 7.1 `--http-addr` 命令行参数

当前 daemon 的参数解析非常简单（`std::env::args().nth(1)` 作为配置文件路径）。需新增 `--http-addr` 参数解析，覆盖 `config.daemon.http_listen_addr`。

不引入 clap 等依赖，手动解析即可：
- 扫描 `std::env::args()`，查找 `--http-addr` 后面的值
- 若找到，覆盖 `config.daemon.http_listen_addr`
- 不影响现有的第一个位置参数（配置文件路径）逻辑

---

## 8. 依赖

### 8.1 Rust 依赖（visp-desktop）

| 依赖 | 用途 |
|------|------|
| `tauri` | 桌面应用框架 |
| `reqwest` | health check HTTP 请求 |
| `tokio` | 异步运行时（health check 轮询） |
| `serde` / `serde_json` | Tauri 命令序列化 |

### 8.2 前端依赖

| 依赖 | 用途 |
|------|------|
| `@tauri-apps/api` | 调用 Tauri 命令（`invoke('get_server_url')`） |

### 8.3 Workspace 改动

- `Cargo.toml` 的 `members` 新增 `"crates/visp-desktop"`
- visp-desktop 不依赖任何 visp-* crate（daemon 作为独立子进程运行）

---

## 9. 验收标准

1. `cargo tauri dev` 能启动桌面应用，前端正常显示
2. 能创建会话、发送消息、收到 LLM 流式回复
3. 关闭窗口后 daemon 进程正确终止（`ps aux | grep visp-daemon` 无残留）
4. 端口被占用时自动选择下一个可用端口
5. `cargo tauri build` 生成可安装的桌面应用包

---

## 10. 不做

- 不做 daemon 内嵌模式（保持子进程模式）
- 不做自动更新、签名、公证
- 不做系统托盘、全局快捷键
