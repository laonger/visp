# visp-desktop 工作计划

## 概述

将 visp Web 前端打包为 Tauri 桌面应用。Tauri 后端以子进程方式启动 `visp-daemon`，前端通过动态注入的地址与 daemon 通信。

涉及三个层面：
1. daemon 新增 `--http-addr` 命令行参数
2. 前端通信地址动态注入（新增 `config.ts` + 改 `main.ts`）
3. 新建 `visp-desktop` crate（Tauri 应用 + 进程管理）

---

## 步骤 1：daemon 新增 `--http-addr` 参数

### 1a：实现 `--http-addr` 参数解析

#### 🔴 红 - 测试

在 `crates/visp-daemon/src/main.rs` 的 `#[cfg(test)] mod tests` 中新增测试：

| # | 测试用例 | 描述 |
|---|---------|------|
| 1 | `test_parse_http_addr_arg` | 参数 `--http-addr 127.0.0.1:9999` 正确解析为 `Some("127.0.0.1:9999")` |
| 2 | `test_parse_http_addr_missing_value` | 参数 `--http-addr` 后无值时返回 `None` |
| 3 | `test_parse_http_addr_absent` | 无 `--http-addr` 参数时返回 `None` |
| 4 | `test_parse_http_addr_with_config_path` | 同时传配置文件路径和 `--http-addr` 时两者都能正确解析 |

#### 🟢 绿 - 实现

在 `crates/visp-daemon/src/main.rs` 中：
- 新增 `parse_http_addr()` 函数：扫描 `std::env::args()` 查找 `--http-addr` 及其后的值
- 在 `main()` 中调用该函数，若返回 `Some(addr)` 则覆盖 `config.daemon.http_listen_addr`
- 不影响现有的 `std::env::args().nth(1)` 配置文件路径解析逻辑

#### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-daemon -- test_parse_http_addr
cargo check -p visp-daemon
```

#### 📦 提交

```
feat(daemon): add --http-addr command line argument
```

---

## 步骤 2：前端通信地址动态注入

### 2a：新增 `config.ts` + 改造 `client.ts` 和 `websocket.ts`

#### 🟢 绿 - 实现

**新增 `frontend/src/api/config.ts`**：
- 导出 `apiBase` 变量（默认 `/api`）
- 导出 `wsBase` 变量（默认同源 `/api/chat`）
- 导出 `initServerUrl(url: string)` 函数：设置 `apiBase` 为 `${url}/api`，`wsBase` 为 `${url}/api/chat`（根据 url 协议自动推导 ws/wss）

**改动 `frontend/src/api/client.ts`**：
- 删除 `const API_BASE = '/api'`
- 从 `config.ts` 导入 `apiBase`，替换所有 `API_BASE` 引用

**改动 `frontend/src/api/websocket.ts`**：
- 构造函数默认 URL 从 `config.ts` 导入 `wsBase`

#### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npx vue-tsc -b --noEmit
```

### 2b：改造 `main.ts` + 添加依赖

#### 🟢 绿 - 实现

**改动 `frontend/src/main.ts`**：
- 检测 `window.__TAURI_INTERNALS__` 判断是否在 Tauri 环境
- 若在 Tauri 中：`import('@tauri-apps/api').then(tauri => tauri.invoke('get_server_url'))` 获取地址，调用 `initServerUrl(url)` 后再挂载 Vue app
- 若在浏览器中：直接挂载（保持现有行为）

**改动 `frontend/package.json`**：
- `dependencies` 新增 `"@tauri-apps/api": "^2"`

#### 🧪 测试 -> 🔍 类型检查

```bash
cd frontend && npm install && npx vue-tsc -b --noEmit
```

#### 📦 提交

```
feat(frontend): dynamic server URL injection for Tauri desktop mode
```

---

## 步骤 3：visp-desktop crate 骨架

### 3a：Crate 初始化 + Tauri 配置

#### 🟢 绿 - 实现

**新增 `crates/visp-desktop/Cargo.toml`**：
- 依赖 `tauri`、`reqwest`、`tokio`、`serde`、`serde_json`
- `build-dependencies`：`tauri-build`

**新增 `crates/visp-desktop/build.rs`**：
- 调用 `tauri_build::build()`

**新增 `crates/visp-desktop/tauri.conf.json`**：
- `build.frontendDist`：`../../frontend/dist`
- `build.devUrl`：`http://localhost:5173`
- `app.window`：标题 "visp"，1200x800
- `app.security.csp`：`default-src 'self'; connect-src 'self' http://127.0.0.1:* ws://127.0.0.1:*; style-src 'self' 'unsafe-inline'`
- `bundle.resources`：`["binaries/visp-daemon"]`

**新增 `crates/visp-desktop/src/main.rs`**：
- 最小 Tauri 应用骨架：创建窗口、加载前端页面
- 暂不注册命令，暂不管理 daemon

**改动根 `Cargo.toml`**：
- `members` 新增 `"crates/visp-desktop"`

**新增 `crates/visp-desktop/icons/`**：
- 占位图标文件（从 Tauri 默认模板复制）

#### 🧪 测试 -> 🔍 类型检查

```bash
cargo check -p visp-desktop
```

#### 📦 提交

```
feat(desktop): scaffold visp-desktop Tauri crate
```

### 3b：端口分配模块

#### 🔴 红 - 测试

在 `src/port.rs` 的 `#[cfg(test)] mod tests` 中：

| # | 测试用例 | 描述 |
|---|---------|------|
| 1 | `test_find_available_port` | 从 8080 开始找到可用端口 |
| 2 | `test_find_available_port_skip_occupied` | 8080 被占用时跳到 8081 |
| 3 | `test_find_available_port_range_exhausted` | 8080-8090 全被占用时返回错误 |

#### 🟢 绿 - 实现

**新增 `crates/visp-desktop/src/port.rs`**：
- `find_available_port(start: u16, max_attempts: u16) -> Result<u16>`
- 逻辑：从 `start` 开始尝试 `TcpListener::bind(("127.0.0.1", port))`，成功则释放并返回该端口，失败则递增

#### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-desktop -- port
cargo check -p visp-desktop
```

#### 📦 提交

```
feat(desktop): port allocation module
```

### 3c：daemon 子进程管理模块

#### 🔴 红 - 测试

在 `src/daemon.rs` 的 `#[cfg(test)] mod tests` 中：

| # | 测试用例 | 描述 |
|---|---------|------|
| 1 | `test_resolve_daemon_binary_dev` | 开发模式下定位到 `target/debug/visp-daemon` 路径（mock `CARGO_MANIFEST_DIR`） |
| 2 | `test_build_daemon_args` | 构造 `--http-addr` 参数列表正确 |
| 3 | `test_wait_for_ready_success` | mock HTTP 200 响应时返回 true |
| 4 | `test_wait_for_ready_timeout` | mock 无响应时超时返回 false |

#### 🟢 绿 - 实现

**新增 `crates/visp-desktop/src/daemon.rs`**：

- `resolve_daemon_binary() -> Result<PathBuf>`：
  - 开发模式：`cfg!(debug_assertions)` 时相对于 `CARGO_MANIFEST_DIR` 向上找 `target/debug/visp-daemon`
  - 生产模式：通过 `tauri::api::path::resource_dir()` 定位 `binaries/visp-daemon`

- `spawn_daemon(port: u16) -> Result<Child>`：
  - 定位二进制
  - 构造参数 `["--http-addr", "127.0.0.1:{port}"]`
  - 设置工作目录为当前目录
  - 开发模式：`Stdio::inherit()`；生产模式：`Stdio::piped()` 后写入日志文件
  - `Command::spawn()`

- `wait_for_ready(url: &str, timeout_secs: u64) -> bool`：
  - 循环 `reqwest::get("{url}/api/health")`，间隔 200ms
  - 收到 200 响应或超时

- `kill_daemon(child: &mut Child)`：
  - Unix：`nix::sys::signal::kill(Pid::from_raw(pid), Signal::SIGTERM)` -> 等待 5s -> 若存活 `SIGKILL`
  - Windows：`Command::new("taskkill").args(["/PID", &pid, "/T", "/F"])`

#### 🧪 测试 -> 🔍 类型检查

```bash
cargo test -p visp-desktop -- daemon
cargo check -p visp-desktop
```

#### 📦 提交

```
feat(desktop): daemon subprocess management module
```

### 3d：Tauri 命令 + 生命周期整合

#### 🟢 绿 - 实现

**改动 `crates/visp-desktop/src/main.rs`**：

- 注册 Tauri 命令 `get_server_url`：从 `AppState` 中获取已分配的端口，返回 `http://127.0.0.1:{port}`

- `setup` 钩子：
  1. `find_available_port(8080, 10)` -> port
  2. `spawn_daemon(port)` -> child
  3. 将 port 和 child 存入 Tauri `AppState`（通过 `app.manage(state)`）
  4. `wait_for_ready(url, 10)` -> 若超时显示错误对话框后退出
  5. 创建主窗口

- `on_window_event(CloseRequested)`：
  1. 从 `AppState` 取出 child
  2. `kill_daemon(&mut child)`

- `mod` 声明：`mod daemon; mod port;`

#### 🧪 测试 -> 🔍 类型检查

```bash
cargo check -p visp-desktop
```

#### 📦 提交

```
feat(desktop): integrate daemon lifecycle with Tauri app
```

---

## 步骤 4：端到端验证

### 4a：开发模式联调

#### 🟢 绿 - 实现

- 确保 `cargo build -p visp-daemon` 产出二进制
- 确保 `cd frontend && npm run dev` 正常
- 运行 `cargo tauri dev`
- 验证：窗口弹出、daemon 启动、能创建会话、能发消息收回复、关闭窗口后 daemon 进程消失

#### 🧪 验证

```bash
# 构建依赖
cargo build -p visp-daemon

# 启动 Tauri 开发模式
cd crates/visp-desktop && cargo tauri dev

# 手动验证清单：
# [ ] 窗口正常弹出，前端正常渲染
# [ ] 创建新会话成功
# [ ] 发送消息，收到 LLM 流式回复
# [ ] thinking 正常显示
# [ ] 关闭窗口后 ps aux | grep visp-daemon 无残留
```

#### 📦 提交

```
test(desktop): e2e verification in dev mode
```

---

## Wave 并行策略

### Wave 1：独立基础模块（2 个并行任务，并行）

- 任务 A: 步骤 1a（daemon `--http-addr` 参数）
- 任务 B: 步骤 2a + 2b（前端通信地址注入）

> 两者无文件交叉、无依赖关系，可并行。

### Wave 2：Desktop crate 骨架（1 个任务，串行）

- 任务 A: 步骤 3a（Crate 初始化 + Tauri 配置）

> 依赖 Wave 1 完成（需要前端改动到位才能配置 frontendDist）。

### Wave 3：Desktop 核心模块（2 个并行任务，并行）

- 任务 A: 步骤 3b（端口分配模块）
- 任务 B: 步骤 3c（daemon 子进程管理模块）

> 两者无文件交叉，可并行。均依赖 Wave 2 的 crate 骨架。

### Wave 4：整合（1 个任务，串行）

- 任务 A: 步骤 3d（Tauri 命令 + 生命周期整合）

> 依赖 Wave 3 的 port 和 daemon 模块。

### Wave 5：端到端验证（1 个任务，串行）

- 任务 A: 步骤 4a（开发模式联调）

> 依赖所有前置步骤。

---

## 依赖关系总览

```
Wave 1
  ├── 1a (daemon --http-addr)  ──────────────┐
  └── 2a+2b (frontend config.ts) ────────────┤
                                              │
Wave 2                                        │
  └── 3a (crate skeleton) ◄───────────────────┤
        │                                     │
Wave 3  ├── 3b (port.rs)  ──────┐             │
        └── 3c (daemon.rs) ─────┤             │
                                 │             │
Wave 4                          │             │
  └── 3d (integrate) ◄───────────┘             │
        │                                     │
Wave 5  │                                      │
  └── 4a (e2e) ◄───────────────────────────────┘
```

---

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|------|--------|---------|------|---------|
| 1 | 2 | visp-daemon | 1a | 4 |
| 1 | 2 | frontend | 2a+2b | 类型检查 |
| 2 | 1 | visp-desktop | 3a | 编译检查 |
| 3 | 2 | visp-desktop | 3b | 3 |
| 3 | 2 | visp-desktop | 3c | 4 |
| 4 | 1 | visp-desktop | 3d | 编译检查 |
| 5 | 1 | 全栈 | 4a | 手动验证 |

---

## 备注

- Tauri v2 API：使用 `tauri::Builder` + `invoke_handler` + `manage` 模式
- `nix` crate 用于 Unix 信号发送，仅在 `#[cfg(unix)]` 下编译
- Windows 进程终止使用 `std::process::Command::new("taskkill")`，无需额外依赖
- 开发模式下 `cargo tauri dev` 需要 `frontend/` 的 Vite dev server 运行在 5173 端口
- 生产构建需要先 `npm run build` 再 `cargo tauri build`
- daemon 二进制在构建时需要手动复制到 `binaries/`（或通过 build script 自动化）
