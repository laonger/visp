# 功能畅想：TUI 内嵌 Shell 分窗（daemon 侧 PTY）

> 状态：头脑风暴，无实现排期。
> 目标：在 visp-tui 中打开一个可开关的分窗（pane），内嵌一个交互式 shell。
> 核心约束：**shell 运行在 daemon 端，TUI 只负责显示与输入转发**。

## 1. 架构总览

```
┌───────── TUI ─────────┐          ┌──────────── daemon ────────────┐
│ 键盘 → 转义序列编码    │  Input   │  PtyManager                    │
│ ANSI 解析 → 终端网格   │ ───────▶ │   └─ PTY($SHELL) fork 进程组   │
│ 终端网格 → ratatui 渲染│ ◀─────── │  Output                        │
│ Resize 消息            │  Resize  │  pty.resize()                  │
└────────────────────────┘          └────────────────────────────────┘
```

- daemon 通过 PTY fork 用户 `$SHELL`，持有 master fd，负责进程生命周期。
- daemon 与 TUI 之间只传输**原始字节流**（键盘输入字节 / 终端输出字节）+ resize 消息。
- TUI 侧做终端模拟（ANSI 解析 → cell 网格），渲染进 ratatui 的 pane。
- 好处：shell 生命周期跟随 daemon，TUI 断开/重连不影响 shell；daemon 关停时统一回收。

## 2. 协议设计（visp.proto）

新增独立 bidi RPC，**不**塞进现有 `Chat` 流的 oneof（避免污染已有 13 种 `ServerMessage`）：

```proto
service CoderDaemon {
  // ... 现有 RPC ...
  rpc Pty(stream PtyClientMessage) returns (stream PtyServerMessage);
}

message PtyClientMessage {
  oneof kind {
    PtyAttach attach = 1;        // 连接/重连时 attach 到某个 pane
    bytes  input = 2;            // 键盘编码后的字节
    PtyResize resize = 3;        // TUI pane 尺寸变化
  }
}

message PtyAttach { string pane_id = 1; }   // 空则新建
message PtyResize  { uint32 cols = 1; uint32 rows = 2; }

message PtyServerMessage {
  oneof kind {
    bytes output = 1;            // PTY 原始输出字节
    PtyAttached attached = 2;    // 确认 pane_id + 当前尺寸
    PtyClosed closed = 3;        // shell 已退出（含 exit code）
  }
}
```

`pane_id` 预留多 pane 扩展；MVP 只支持一个 pane。

## 3. Daemon 侧

### 3.1 PtyManager

- 新建 `PtyManager`，以 `Arc<PtyManager>` 挂到 `CoderDaemonService`（参照现有共享状态注入模式，`service.rs:105-153`）。
- 内部 `HashMap<String, PtySession>`，每个 session 包含：
  - PTY master（依赖 `portable-pty`，跨平台、维护好）
  - 子进程句柄（`$SHELL`，fork 进程组）
  - outbound 发送端（`mpsc` 或 broadcast）
- RPC 实现照抄现有 `chat` 双向流模板（`service.rs:498-975`）：
  - inbound task：读客户端流，`Input` 写 PTY master，`Resize` 调 `pty.resize()`；
  - outbound task：循环读 PTY 输出 → `PtyServerMessage::Output` 发帧。

### 3.2 生命周期与关停

- **TUI 断开**：默认 detach 保留 shell（空闲超时可配，如 30min 后 SIGHUP）；重连可 `Attach` 回来继续看输出。
- **shell 退出**：发 `PtyClosed`（带 exit code），清理 session。
- **daemon 关停**：挂进 `shutdown.rs` 的关停路径，对每个 session 杀整个进程组——可复用 `visp-tools/bash.rs:227-253` 现成的 `process_group(0)` + kill 模式。
- 安全边界：PTY 会话等价于在 daemon 工作目录开了一个真实 shell，权限与 daemon 相同；MVP 不做沙箱，文档中注明。

### 3.3 输出洪泛

- `cat` 大文件等场景吞吐很高：
  - daemon outbound channel 容量给大（如 256+），小帧可合并（如 4KB 或 10ms 窗口）；
  - TUI 端终端模拟器只保留最终网格状态，天然无需背压积压历史帧。

## 4. TUI 侧

### 4.1 布局

- 在主布局（`ui.rs:368-376`）增加可开关 pane：对话区 `Min(1)` + 终端 pane `Length(N)`。
- 快捷键（待定）：如 `Ctrl+T` 开/关 pane，`Ctrl+J`/`Ctrl+K` 或点击切换 focus。
- pane 聚焦时输入转发给 PTY；失焦时回到 textarea 正常输入。

### 4.2 终端模拟

- 依赖 `alacritty_terminal`（vte parser + `Term` 网格）：
  - 完整支持备用屏，嵌套 vim/htop/less 能正确渲染；
  - 备选 `vt100` crate 更轻，但嵌套 alt-screen 支持弱，不推荐。
- 渲染：把 `Term` 网格逐 cell 写进 pane 的 `ratatui::Buffer`。
- 输出经 mpsc channel 进主事件循环（`event.rs:225` 的 `select!` 新分支），复用 `needs_render` 节流。

### 4.3 客户端连接

- 新建 `PtyHandle`（仿照 `ChatHandle`，`client.rs:104-124`）：独立 bidi 流 + `mpsc::channel`，不占用 chat 流的 16 容量缓冲。
- 键盘编码：crossterm `KeyEvent` → 转义序列字节需手写（方向键/F 键/修饰键组合），琐碎但直接。
- `Event::Resize` 时同步发 `PtyResize`。
- MVP 不转发鼠标事件、不转发 OSC（剪贴板等），后续再说。

## 5. 已知风险 / 待定项

| 项 | 说明 |
|---|---|
| 按键编码 | crossterm → 转义序列手写，边界情况多（Ctrl+字母、Alt、F1-F12、粘贴） |
| 嵌套全屏程序 | vim/htop 依赖备用屏，`alacritty_terminal` 可正确处理，但渲染细节需实测 |
| 鼠标/OSC 转发 | MVP 不做；shell 内的鼠标程序（如 htop 鼠标模式）将不可交互 |
| 滚动回看 | 终端模拟器 scrollback 是否保留、TUI 内如何滚动，待定 |
| 多 pane | 协议已预留 pane_id，MVP 单 pane |
| 安全 | shell 权限等同 daemon，无沙箱；远程 daemon 场景下等于远程 shell，需明确文档 |
| 断线语义 | detach + 空闲超时（建议默认），还是直接杀，待定 |

## 6. 工作量粗估

| 模块 | 内容 | 估时 |
|---|---|---|
| proto | Pty RPC + 消息定义 | 0.5d |
| daemon | PtyManager + bidi 流 + 生命周期/关停 | 1d |
| tui | pane 布局 + 终端模拟渲染 + 输入路由 + PtyHandle | 1~1.5d |
| 联调 | 洪泛节流、resize、嵌套程序实测 | 0.5d |

合计约 3 天（MVP：单 pane、无鼠标转发、detach 语义）。
