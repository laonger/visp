# visp 工作计划：Desktop 游戏发布功能

> 日期：2026-08-14
> 前置：设计文档 `docs/design/2026-08-14-desktop-publish-game-design.md`（已审核通过）
> 遵循：TDD 完整循环（红→绿→测试→类型检查→重构→提交）

## 概述

在 GamePreviewDrawer 新增「发布」按钮：daemon 代理将游戏项目目录打包 ZIP 并 multipart 上传外部平台（`POST /api/game/upload`）。涉及 visp-config（配置）、visp-daemon（打包/封面/上传路由）、visp-web（client + 弹窗）。

**质量门**：`cargo test` + `cargo clippy -D warnings` + `cargo fmt --check` + 前端 `vitest run` + `vue-tsc`。

---

## 步骤 1：基础设施（无测试，编译验证）

### 1a：workspace 依赖 + visp-daemon 引入 reqwest

- workspace 根 `Cargo.toml`：`zip` 加入 `[workspace.dependencies]`；`reqwest` 的 features 增加 `multipart`。
- `crates/visp-daemon/Cargo.toml`：引入 `zip`、`reqwest`（workspace 依赖）。

#### 🧪 验证
```bash
cargo check -p visp-daemon
```

#### 📦 提交
```
build(workspace): add zip dep and reqwest multipart feature
```

---

## 步骤 2：后端核心纯函数 + 前端 API 层（Wave 1，4 个并行）

### 2a：visp-config 新增 `[publish]` 配置段

#### 🔴 红 — 测试
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 解析含 `[publish] upload_url` 的 TOML | `publish.upload_url == Some(url)` |
| 2 | 解析无 `[publish]` 段的旧配置（回归） | 不报错，`publish.upload_url == None` |
| 3 | `DaemonConfig::default()` | `publish.upload_url == None` |
| 4 | 项目级/全局配置合并后 publish 段仍生效 | 合并结果保留 upload_url |

#### 🟢 绿 — 实现
`config.rs` 新增 `PublishSection { upload_url: Option<String> }`，`DaemonConfig` 增加 `pub publish: PublishSection`（`#[serde(default)]`）；检查 `load_config()` 合并逻辑无需改动（与 llm 等段一致）。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-config && cargo clippy -p visp-config -- -D warnings
```

#### 📦 提交
```
feat(config): add [publish] section with optional upload_url
```

### 2b：打包纯函数

新增模块（如 `visp-daemon/src/http/routes/publish.rs` 或独立 `publish/zip.rs`）：`build_game_zip(project_path) -> Result<Vec<u8>, String>`，递归遍历、排除规则、相对路径条目写入 ZIP 内存缓冲。

#### 🔴 红 — 测试（tempfile 构造临时项目）
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 项目含 index.html + 子目录资源 | zip 条目含 index.html 与资源，路径为相对路径 |
| 2 | 排除 `.visp/` `.git/` `node_modules/` `.codegraph/` `target/` `.DS_Store` | zip 不含这些条目 |
| 3 | 排除对任意层级生效（子目录下的 node_modules） | 子层级排除项也被排除 |
| 4 | 条目路径无绝对路径 / `..` 前缀 | 全部为 `strip_prefix` 后相对路径 |
| 5 | 项目目录不存在 | Err |
| 6 | 空目录 | 成功，zip 无条目 |

#### 🟢 绿 — 实现
同步 `zip` crate 写入 `Vec<u8>`；遍历用递归 walk；排除项为目录/文件名匹配且任意层级生效；条目一律相对路径。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-daemon publish && cargo clippy -p visp-daemon -- -D warnings
```

#### 📦 提交
```
feat(daemon): add game project zip builder with exclusion rules
```

### 2c：封面查找纯函数

`find_cover(project_path) -> Option<PathBuf>`：根目录 + 常见资源目录（assets/images/img/public）第一层，大小写不敏感，按序 `cover.png/jpg/jpeg/webp/gif`，命中校验 ≤10MB 超限降级为未命中。

#### 🔴 红 — 测试
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 根目录 `cover.png` | 找到 |
| 2 | 大写 `cover.PNG`（大小写不敏感） | 找到 |
| 3 | 子目录 `assets/cover.jpg` | 找到 |
| 4 | 根与 assets 同时存在 | 根目录优先 |
| 5 | `cover.png` 与 `cover.jpg` 同时存在 | png 优先（白名单序） |
| 6 | 全部不存在 | None |
| 7 | 命中但 >10MB | 视为未命中，继续候选；全超限 → None |
| 8 | 非白名单后缀（cover.bmp） | 忽略 |

#### 🟢 绿 — 实现
按目录序 + 文件名序双重优先级遍历候选，文件大小校验超限跳过。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-daemon publish && cargo clippy -p visp-daemon -- -D warnings
```

#### 📦 提交
```
feat(daemon): add game cover auto-discovery with size fallback
```

### 2d：前端 API 层（client.ts + types.ts）

新增 `ApiError extends Error { status: number }`；`publishGame(sessionId, gameName, coverFile?)` 用 FormData 调 `POST /api/sessions/{id}/publish`；响应类型 `PublishResult`（gameId/name/playUrl/zipUrl/createdAt）。

#### 🔴 红 — 测试（mock fetch）
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 200 成功 | 返回解析后的 PublishResult |
| 2 | 422 | 抛 `ApiError`，`status == 422` |
| 3 | 400 / 502 / 网络错误 | 抛 `ApiError` 或 Error，message 含 body 文本 |
| 4 | 请求体 FormData 字段正确 | game_name + cover（有/无封面两种） |
| 5 | 既有 `request<T>` 调用方行为不变（回归） | 现有 fetch 测试通过 |

#### 🟢 绿 — 实现
`request<T>` 改抛 `ApiError`（携带 status），`publishGame` 复用 FormData 模式（参照 `uploadImage`）。

#### 🧪 测试 → 🔍 类型检查
```bash
cd visp-web && npx vitest run src/api && npx vue-tsc --noEmit
```

#### 📦 提交
```
feat(web): add publishGame api client with ApiError
```

---

## 步骤 3：后端路由整合 + 前端弹窗（Wave 2，2 个并行）

### 3a：publish 路由 + AppState 注入

新增 `POST /api/sessions/{id}/publish` handler：校验 → 封面解析（请求携带优先，否则自动查找，缺失 422）→ 可运行性校验（根 + dist/build/out/public/www 有 index.html）→ `spawn_blocking` 打包 → 大小预检（200MB 上限，阈值逻辑抽纯函数便于测试）→ 独立 client（300s 超时）multipart 上传 → 错误归一（平台失败 502 包装）→ 成功绝对化 playUrl/zipUrl 返回。

`AppState` 增加 `publish_upload_url: Option<String>`；`main.rs` 构建时从 config 注入；`routes/mod.rs` 注册路由。

#### 🔴 红 — 测试
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 未配置 upload_url | 400 |
| 2 | 会话不存在 | 404 |
| 3 | 项目无可运行 index.html（根与 5 个构建目录皆无） | 400 |
| 4 | 项目仅 `dist/index.html` | 通过校验（平台扁平化对齐） |
| 5 | 请求未带封面且自动查找不到 | 422 COVER_REQUIRED |
| 6 | 请求带非法后缀封面 | 400 |
| 7 | 请求带超 10MB 封面 | 400 |
| 8 | 大小预检纯函数：200MB 边界 | 恰好 200MB 通过，超限拒绝 |
| 9 | 上传成功 | 返回 gameId/name/playUrl(绝对)/zipUrl(绝对)/createdAt |
| 10 | 平台返回相对 playUrl | 以 upload_url 的 origin 绝对化 |
| 11 | 平台非 2xx | 502 + 包装平台状态码/body |
| 12 | multipart 组装（本地假平台服务校验收到的字段） | game_name/zip_file/cover 正确 |

> 测试方式：路由 handler 的上传部分依赖注入（`reqwest::Client` + upload_url），测试用本地 axum 假平台服务验证上传与响应解析。

#### 🟢 绿 — 实现
参照 `upload_image` 的 multipart 接收模式；上传逻辑抽独立函数便于注入假平台；错误码按设计文档 §4.2 归一。

#### 🧪 测试 → 🔍 类型检查
```bash
cargo test -p visp-daemon && cargo clippy -p visp-daemon -- -D warnings && cargo fmt --check
```

#### 📦 提交
```
feat(daemon): add publish route with zip/cover/upload pipeline
```

### 3b：发布弹窗组件（PublishGameModal.vue）

弹窗：game_name 输入框（默认值 prop）、封面 `<input type="file">` 选择 + 预览、发布按钮 + loading、成功显示绝对 playUrl 链接、422 提示选择封面、错误信息展示、关闭。

#### 🔴 红 — 测试（shallowMount + mock client）
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 渲染默认 game_name | 输入框值为 prop 传入值 |
| 2 | 用户修改 game_name | 提交时携带新值 |
| 3 | 选择封面文件 | 显示预览、提交时携带 File |
| 4 | 提交调用 publishGame | mock 被调用（含参数） |
| 5 | 成功 | 显示 playUrl 链接 |
| 6 | 422 | 提示选择封面，不关闭弹窗 |
| 7 | 其他失败 | 显示错误信息 |
| 8 | loading 中 | 按钮 disabled |
| 9 | 关闭 | 触发 close 事件 |
| 10 | 不选封面也可提交 | 提交时 cover 为 undefined |

#### 🟢 绿 — 实现
Vue 3 + `<script setup>` + Tailwind 样式（参照 GamePreviewDrawer 现有风格）。

#### 🧪 测试 → 🔍 类型检查
```bash
cd visp-web && npx vitest run src/components/chat && npx vue-tsc --noEmit
```

#### 📦 提交
```
feat(web): add PublishGameModal component
```

---

## 步骤 4：GamePreviewDrawer 集成（Wave 3，串行）

### 4a：发布按钮 + 弹窗挂载

GamePreviewDrawer 头部 Reload 左侧加「发布」按钮；点击打开发布弹窗；game_name 默认值取当前会话 `SessionDto.project_path` basename（fetchSession 已有能力）；弹窗关闭事件处理。

#### 🔴 红 — 测试
| # | 测试用例 | 预期 |
|---|---|---|
| 1 | 渲染发布按钮 | 按钮存在，标题正确 |
| 2 | 点击按钮 | 弹窗组件被挂载 |
| 3 | 弹窗关闭 | 弹窗卸载 |
| 4 | 无当前会话 | 按钮不渲染或点击无效 |
| 5 | game_name 默认值 = project_path basename | 弹窗收到正确默认值 |

#### 🟢 绿 — 实现
GamePreviewDrawer 加按钮 + 本地 `publishOpen` 状态 + 条件渲染 PublishGameModal。

#### 🧪 测试 → 🔍 类型检查
```bash
cd visp-web && npx vitest run && npx vue-tsc --noEmit
```

#### 📦 提交
```
feat(web): add publish button to GamePreviewDrawer
```

---

## Wave 并行策略

| Wave | 任务 | 并行度 |
|---|---|---|
| Wave 0 | 1a | 串行前置（编译前提） |
| Wave 1 | 2a 配置 / 2b 打包 / 2c 封面 / 2d 前端 client | **4 并行**（互不依赖） |
| Wave 2 | 3a 后端路由（依赖 2a/2b/2c）/ 3b 前端弹窗（依赖 2d） | **2 并行** |
| Wave 3 | 4a 集成（依赖 3b） | 串行 |

## 依赖关系总览

```
1a (workspace deps)
  ├── 2a (config) ────────────┐
  ├── 2b (zip builder) ───────┤
  ├── 2c (cover finder) ──────┼──▶ 3a (publish route + AppState + main.rs)
  └── 2d (client.ts/types) ───┼──▶ 3b (PublishGameModal)
                              └──▶ 4a (GamePreviewDrawer 集成)
```

## 测试覆盖汇总

| Wave | 并行数 | 模块 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 0 | 1 | workspace/daemon Cargo.toml | 1a | 编译验证 |
| 1 | 4 | visp-config | 2a | 4 |
| 1 | 4 | visp-daemon zip | 2b | 6 |
| 1 | 4 | visp-daemon cover | 2c | 8 |
| 1 | 4 | visp-web api | 2d | 5 |
| 2 | 2 | visp-daemon publish | 3a | 12 |
| 2 | 2 | visp-web modal | 3b | 10 |
| 3 | 1 | visp-web drawer | 4a | 5 |
| 合计 | | | | 50 |

## 备注

- **提交粒度**：一个子步骤一个 commit，按上述消息规范。
- **依赖变更风险**：reqwest 加 multipart feature 影响所有使用方（仅编译时间增加，无行为破坏）；zip 为新增依赖。
- **前端 fetch mock**：参照现有 `DirectoryPicker.test.ts` 风格（vitest + shallowMount + vi.mock）。
- **上传测试**：假平台用本地 axum 服务，避免外部网络依赖。
- **不做项**（记录到 TODO）：平台 API key/header 支持（未来扩展）；发布幂等（平台无幂等键，接受重复风险）；Tauri 新窗口打开外部 URL 的系统浏览器行为（实现后手动验证）。
