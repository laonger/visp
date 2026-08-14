# Desktop 游戏发布功能设计

> 日期：2026-08-14
> 状态：已修订（按 oracle 审核意见，待用户确认）
> 范围：visp-daemon（主）、visp-config（配置）、visp-web（前端）

## 1. 需求概述

在 desktop（visp-web 前端）的游戏预览抽屉（GamePreviewDrawer）中新增「发布」按钮：

1. 用户点击发布后，将当前会话的游戏项目目录打包为 ZIP。
2. 通过 daemon 代理上传到外部游戏平台（`POST /api/game/upload`，multipart 表单）。
3. 上传成功后展示平台返回的 playUrl。

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 上传架构 | daemon 代理上传（前端只调用 daemon 端点） |
| 封面图来源 | daemon 自动在游戏目录查找；找不到则由用户在发布弹窗中选择本地图片 |
| 网站地址 | daemon.toml 配置 `[publish] upload_url` |
| game_name 默认值 | 会话项目目录名，弹窗中可编辑 |

## 2. 架构概览

```
┌──────────┐  POST /api/sessions/:id/publish   ┌───────────────────┐
│ visp-web │ ─────────────────────────────────▶ │   visp-daemon    │
│ (Tauri)  │      multipart 表单                │                   │
└──────────┘                                    │ 1. 校验 + 封面解析 │
                                                │ 2. 打包项目目录为  │
                                                │    ZIP（blocking）│
                                                │ 3. multipart 上传 │
                                                │ 4. 归一化错误码   │
                                                └─────────┬─────────┘
                                                          │ reqwest multipart
                                                          ▼
                                              ┌─────────────────────┐
                                              │ 外部游戏平台         │
                                              │ POST /api/game/     │
                                              │ upload              │
                                              └─────────────────────┘
```

**选择 daemon 代理的原因**：
- 前端是 Tauri webview，无法直接读取本地文件系统，ZIP 打包必须在 daemon 端完成。
- 代理上传避免前端直连外部平台带来的 CORS 限制与 Tauri CSP 放宽（当前 CSP 仅放行 127.0.0.1）。
- 避免「前端下载 ZIP → 再上传」的双倍传输。

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-config | 新增 `[publish]` 配置段（`upload_url: Option<String>`），随 `DaemonConfig` 加载与合并，`#[serde(default)]` 保证旧配置兼容 |
| visp-daemon / http / routes | 新增发布路由（`POST /api/sessions/:id/publish`）：校验请求、封面解析（先）、打包 ZIP（`spawn_blocking`）、multipart 上传外部平台、归一化错误、返回结果 |
| visp-daemon / 打包逻辑 | 纯函数（`std::thread` 友好）：将项目目录递归写入 ZIP 内存缓冲（排除内部目录），返回 `zip_bytes: Vec<u8>` |
| visp-daemon / 封面逻辑 | 纯函数：按优先级查找项目目录封面文件，返回 `Option<PathBuf>` |
| visp-web / api | 新增 `publishGame(sessionId, gameName, coverFile?)` 客户端方法 + `ApiError`（携带 HTTP status） |
| visp-web / components | 发布弹窗组件 + GamePreviewDrawer 增加发布按钮与流程状态 |

## 4. 数据流

### 4.1 前端 → daemon

`POST /api/sessions/{id}/publish`

请求体（multipart 表单）：

| 字段 | 类型 | 约束 | 说明 |
|---|---|---|---|
| `game_name` | Form(String) | 1-120 字符 | 游戏名称，前端默认填项目目录名（`SessionDto.project_path` 的 basename，已有能力），用户可改 |
| `cover` | UploadFile（可选） | ≤10MB，后缀 ∈ png/jpg/jpeg/webp/gif | 用户选择的封面；缺省时由 daemon 在项目目录自动查找 |

响应（成功 200，字段清单固定）：

```json
{
  "ok": true,
  "gameId": "uploaded-xxxx",
  "name": "My Game",
  "playUrl": "https://game-platform.example.com/api/game/uploads/uploaded-xxxx/assets/index.html",
  "zipUrl": "https://game-platform.example.com/api/static/games/packages/uploaded-xxxx.zip",
  "createdAt": "2026-08-14T12:00:00"
}
```

> **playUrl/zipUrl 必须由 daemon 绝对化**：平台返回的是相对路径（`/api/game/uploads/...`），前端 `window.open()` 会用 daemon 的 origin 解析，打开错误地址。daemon 从 `upload_url` 提取 scheme+authority 拼接后返回。

### 4.2 错误协议（统一规则）

**原则：错误语义用 HTTP 状态码区分，body 为纯文本**（与 daemon 现有错误风格一致），前端 `ApiError` 按状态码分支。

| 状态码 | 语义 | body 示例 |
|---|---|---|
| 400 | 本地校验失败（游戏不可运行 / upload_url 未配置 / 封面非法） | 纯文本说明 |
| 422 | 封面缺失（`COVER_REQUIRED`） | `COVER_REQUIRED: 未找到封面图，请选择一张封面图片` |
| 502 | 外部平台失败 | `platform error 413: zip too large`（包装平台状态码+body，**不直接透传**，避免平台 400/422 与本地错误码冲突） |
| 500 | 内部错误（打包失败等） | 纯文本 |

前端 `publishGame` 捕获后：`status === 422` → 弹窗引导选择封面重试；其他 → 展示 body 文本。

### 4.3 daemon 内部流程（顺序已按审核意见优化）

1. 按 session_id 查会话，取得 `project_path`。
2. **封面解析（前置，毫秒级）**：
   - 请求携带 `cover` 文件 → 校验大小 ≤10MB、后缀 ∈ 白名单，失败 400；直接使用。
   - 否则自动查找：**根目录第一层 + 常见资源目录（assets/images/img/public）第一层**，文件名大小写不敏感，按序 `cover.png / cover.jpg / cover.jpeg / cover.webp / cover.gif`；命中的封面同样校验 ≤10MB，超限视为未命中继续候选。
   - 两者皆无 → 立即 422 `COVER_REQUIRED`（不进入打包）。
3. **可运行性校验**：根目录 或 `dist/build/out/public/www` 任一目录存在 `index.html`（与平台扁平化优先级语义对齐）；否则 400「游戏不可运行」。
4. **打包（`spawn_blocking`）**：递归遍历 `project_path`，文件以 `strip_prefix` 后的相对路径写入 ZIP 内存缓冲（**绝不写入绝对路径条目**，平台安全校验会拒）。
   - **排除项**（目录/文件名匹配，对任意层级生效）：`.visp/`、`.git/`、`node_modules/`、`.codegraph/`、`target/`、`.DS_Store`。
   - **大小预检**：打包后 `zip_bytes.len() > 200MB → 400`，不发起上传。
5. **上传**：独立 `reqwest::Client`（长超时 300s，与 LLM client 分离），multipart 表单（`game_name` + `zip_file` + `cover`）POST 到 `config.publish.upload_url`。
   - 非 2xx → 502，包装平台状态码与消息。
6. 成功 → 解析平台 `UploadedGameResponse`，绝对化 playUrl/zipUrl，返回前端。

### 4.4 前端交互流程

1. GamePreviewDrawer 头部新增「发布」按钮（位于 Reload/新标签/关闭 左侧）。
2. 点击 → 打开发布弹窗：
   - game_name 输入框（默认 `SessionDto.project_path` basename，可编辑）。
   - 封面选择：`<input type="file" accept="image/*">`，选图后显示预览（可选，不选则 daemon 自动查找）。
   - 「发布」按钮 + 进行中状态（disabled + loading）。
3. 提交 → 调 `publishGame`：
   - 成功 → 显示 playUrl 链接（新标签打开，绝对 URL）。
   - 422 → 提示「未找到封面」，引导选择封面后重试。
   - 其他失败 → 展示错误信息。
4. 弹窗支持关闭与重试。**不做按钮置灰/可用性接口**：未配置 upload_url 时点击提交 → 400 提示（YAGNI，避免为置灰新增端点）。

## 5. 接口与配置

### 5.1 配置（visp-config）

`daemon.toml` 新增段（可选）：

```toml
[publish]
upload_url = "https://game-platform.example.com/api/game/upload"
```

- `PublishSection { upload_url: Option<String> }`，`DaemonConfig.publish` 字段加 `#[serde(default)]` —— **必须为 Option**：存量用户配置无 `[publish]` 段，若为非 Option 且无 default，`load_config()` 反序列化失败导致 daemon 无法启动（回归）。
- 未配置（`None`）→ 发布请求返回 400「未配置 [publish] upload_url」，前端弹窗展示提示。

### 5.2 daemon 依赖变更

- 新增 `zip` crate（workspace 依赖，同步 API + `spawn_blocking`，不引入 async_zip——单次一次性打包，桌面环境，同步足够）。
- `reqwest` 增加 `multipart` feature（workspace 根依赖）。

## 6. 边界情况

| 场景 | 处理 |
|---|---|
| 项目目录不存在 / 无可运行 index.html（根 或 dist/build/out/public/www） | 400，提示游戏不可运行 |
| 上传目标未配置 | 400，提示需配置 `[publish] upload_url` |
| 封面缺失（自动查找 + 用户未选） | 422 `COVER_REQUIRED`，前端引导选择 |
| 用户选封面超 10MB / 后缀非法 | daemon 侧校验，400 |
| 自动查找封面超 10MB | 视为未命中，继续候选；全不合格才 422 |
| 外部平台失败 | 502 + 包装平台状态码/body，状态码语义归一 |
| ZIP > 200MB（本地预检） | 400，不发起上传 |
| 打包期间文件被写 | 读取失败 → 500，用户重试即可（不做文件锁） |
| 排除目录不存在 | 跳过，不报错 |
| 平台返回 playUrl/zipUrl 为相对路径 | daemon 绝对化后返回 |
| 连续点击发布 | 前端 loading 期间 disabled；接受重复发布风险（平台无幂等键） |

## 7. 影响范围

| 文件 | 改动 |
|---|---|
| `crates/visp-config/src/config.rs` | 新增 `PublishSection { upload_url: Option<String> }` + `DaemonConfig.publish`（`#[serde(default)]`） |
| `crates/visp-config` 测试 | 配置解析/合并/缺省兼容测试 |
| `Cargo.toml`（workspace） | 新增 `zip` workspace 依赖；reqwest 加 multipart feature |
| `crates/visp-daemon/Cargo.toml` | 引入 `zip`、`reqwest`（multipart） |
| `crates/visp-daemon/src/http/routes/` | 新增 `publish.rs`（打包 + 封面 + 上传）+ `mod.rs` 注册路由 |
| `crates/visp-daemon/src/http/mod.rs` | `AppState` 增加 `publish_upload_url: Option<String>` |
| `crates/visp-daemon/src/main.rs` | AppState 构建时注入 publish 配置 |
| `visp-web/src/api/client.ts` + `types.ts` | `publishGame` 方法 + `ApiError` + 响应类型 |
| `visp-web/src/components/chat/` | 新增 `PublishGameModal.vue`；`GamePreviewDrawer.vue` 加按钮与状态 |
| 测试 | daemon 打包/封面/上传路由测试（Rust）；前端弹窗与按钮测试（vitest） |

## 8. 测试策略（TDD 重点）

以下三处最容易在实现时产生偏差，列为独立 TDD 任务项：

1. **错误协议 + client.ts ApiError 适配**：422/400/502 分支的识别与前端分支处理。
2. **打包排除规则 + 大小预检**：排除项（含任意层级 node_modules）、相对路径条目断言、200MB 预检。
3. **平台扁平化 index.html 规则对齐**：根目录 + dist/build/out/public/www 的校验，用测试锁死此列表。

另含：封面查找优先级（根+资源目录、大小写不敏感、超限降级）、上传 multipart 组装、路由错误分支、前端按钮/弹窗/成功/失败/COVER_REQUIRED 分支。

## 9. 验证标准

- 新增 Rust 单元测试全部通过（打包、封面、上传、错误分支）。
- 新增前端 vitest 全部通过（按钮、弹窗、成功/失败/422 分支）。
- 既有测试全部通过（无回归）。
- `cargo test`、`cargo clippy -D warnings`、`cargo fmt --check`、前端 `vitest run` + `vue-tsc` 通过。
- 手动验证（可选）：本地起平台服务，端到端发布一个游戏。

## 10. 审核修订记录

按 oracle 审核意见修订（2026-08-14）：

| 编号 | 级别 | 意见 | 修订 |
|---|---|---|---|
| B1 | 阻断 | 配置类型矛盾，旧配置反序列化会崩 | `upload_url: Option<String>` + `#[serde(default)]` |
| I1 | 重要 | 错误响应格式与 client.ts 不兼容 | 改纯文本 + HTTP 状态码语义 + `ApiError` |
| I2 | 重要 | 平台错误透传与本地错误码冲突 | 平台失败归一 502，包装状态码/body |
| I3 | 重要 | 同步打包阻塞 tokio runtime | `spawn_blocking` |
| I4 | 重要 | 封面前置避免重复打包 | 流程调整为封面前置 |
| I5 | 重要 | 缺 ZIP 大小本地预检 | 打包后本地 200MB 预检 |
| I6 | 重要 | index.html 校验与平台扁平化不对齐 | 根 + dist/build/out/public/www |
| I7 | 重要 | 排除规则遗漏 | +`.codegraph/`、`target/`、`.DS_Store`，任意层级生效 |
| I8 | 重要 | 上传超时未定义 | 独立 client，300s 长超时 |
| S1 | 建议 | playUrl 相对路径前端打不开 | daemon 绝对化返回 |
| S2 | 建议 | 封面查找偏弱 | 根 + assets/images/img/public 一层 + 大小写不敏感 + 超限降级 |
| S3 | 建议 | 按钮置灰需新接口（过度设计） | 点击提交后 400 提示 |
| S4 | 建议 | game_name 数据来源未写明 | `SessionDto.project_path` basename（已有） |
| S5 | 建议 | 成功响应字段不明确 | 固定字段清单 + playUrl/zipUrl 绝对化 |
| S6 | 杂项 | ZIP 相对路径/重复发布/新窗口行为 | 已并入相应小节 |
