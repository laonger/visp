# 工作计划：客户端升级检查（client-version）

> 依据设计文档：`docs/design/2026-11-28-client-update-check.md`（已定稿，含问题 1–5 决策）
> 日期：2026-11-28

## 概述

实现客户端升级检查：daemon 新增 `GET /api/client-version/latest` 代理（转发 ggp、5 分钟缓存、失败返回空态）；`[ggp] base_url` 成为发布上传与升级检查的单一来源（`upload_url` 改为派生）；前端新增升级检查 store 与两种 UI（强制更新全屏阻断层 / 可选更新弹窗）；Tauri 壳新增 `open_download_url` command（opener 插件）。

三条并行车道：Rust 后端（config → daemon 路由 → publish 重构）、Tauri 壳（opener command）、前端（store → UI）。

## 步骤 1：`[ggp]` 配置节与 base_url 派生（visp-config）

### 1a：GgpSection 类型与解析

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `ggp_section_from_toml_full` | `[ggp]` 含 base_url/timeout_secs/cache_secs 时正确解析 |
| 2 | `ggp_section_default` | 缺省时 base_url=None、timeout=5、cache=300 |
| 3 | `default_config_contains_ggp` | `default_config()` 与 `DaemonConfig::default()` 含 ggp 节 |

#### 🟢 绿 — 实现
- `config.rs` 新增 `GgpSection { base_url: Option<String>, timeout_secs: u64, cache_secs: u64 }`，挂到 `DaemonConfig.ggp`
- 补全 `Default`/`default_config()` 初始化

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config && cargo clippy -p visp-config`

#### 📦 提交
`feat(config): add [ggp] section with base_url/timeout/cache`

### 1b：base_url 派生与向后兼容迁移

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 4 | `derive_upload_url` | `base_url` → `{base}/game/upload` 拼接正确（含尾斜杠归一） |
| 5 | `derive_client_version_url` | `base_url` → `{base}/client-version/latest` |
| 6 | `migrate_from_publish_upload_url` | 旧 `[publish] upload_url` 且无 ggp.base_url → 推导出 base_url |
| 7 | `migrate_unrecognized_suffix_ignored` | upload_url 尾部非 `/game/upload` → 推导失败，base_url 仍为 None |
| 8 | `explicit_base_url_wins` | ggp.base_url 显式配置时优先于迁移推导 |
| 9 | `base_url_none_disables` | 均未配置 → base_url=None（发布与升级检查均关闭） |

#### 🟢 绿 — 实现
- `GgpSection` 增加派生方法 `upload_url()` / `client_version_url()`（None 安全）
- 配置加载后处理：`publish.upload_url`（deprecated，注释标注）→ 推导 `ggp.base_url`，显式配置优先
- 现有 `test_publish_section_upload_url_from_toml` 等测试按迁移语义调整（回归验证）

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config && cargo clippy -p visp-config`

#### ♻️ 重构
- 若推导逻辑与 `resolve_play_url` 的 host 提取重复，抽公共 helper

#### 📦 提交
`feat(config): derive upload/client-version URLs from [ggp] base_url with legacy migration`

## 步骤 2：daemon 升级检查代理路由（visp-daemon）

### 2a：AppState 扩展与空态结构

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---| 
| 1 | `empty_state_shape` | 空态 JSON 为全 null 字段 + `needs_update: false`，与 ggp 文档结构一致 |
| 2 | `browse_state_fixture_regression` | AppState 构造点（browse.rs 测试 fixture 等）编译通过（回归） |

#### 🟢 绿 — 实现
- `http/mod.rs` AppState 新增：`ggp_base_url: Option<String>`、`ggp_timeout/cache`、`update_cache: Arc<Mutex<Option<(Instant, serde_json::Value)>>>`
- 新增 `routes/client_version.rs`：空态构造函数 + 响应结构
- `main.rs` 装配点改为 `config.ggp`

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon`

#### 📦 提交
`feat(daemon): add ggp state fields and client-version empty state`

### 2b：代理路由 + 缓存 + 失败单轨化

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 3 | `route_returns_empty_when_base_url_none` | 未配置 base_url → 200 空态 |
| 4 | `route_proxies_upstream` | 本地 mock 上游返回 200 有新版 → 透传 JSON，附 `current_version` query |
| 5 | `route_cache_hit` | 5 分钟内二次请求不触达上游（mock 计数） |
| 6 | `route_upstream_error_empty_state` | 上游 500/超时 → 200 空态（单轨化），warn 日志 |
| 7 | `route_explicit_current_version_override` | query 显式传 `current_version` 时覆盖默认值 |

#### 🟢 绿 — 实现
- 注册 `GET /api/client-version/latest`（`routes/mod.rs`）
- reqwest client（`no_proxy`，timeout 取 `ggp.timeout_secs`）请求 `{base}/client-version/latest?current_version=...`
- 缓存 key 含 current_version，TTL 取 `ggp.cache_secs`；上游成功写缓存，失败不写
- 上游非 200/超时/网络错误 → 空态 200 + `tracing::warn!`

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon`

#### ♻️ 重构
- 上游请求逻辑若与 publish.rs 的 reqwest 用法重复，抽公共 client 构建 helper

#### 📦 提交
`feat(daemon): proxy GET /api/client-version/latest with cache and empty-state fallback`

## 步骤 3：publish 路由切换到 base_url（visp-daemon，回归）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `resolve_play_url_from_base_url` | `resolve_play_url` 基于 base_url 提取 host 拼接（原有断言迁移） |
| 2 | `publish_disabled_without_base_url` | base_url=None → 发布接口报"未配置"（原错误路径回归） |
| 3 | `publish_uses_derived_upload_url` | 走派生的 `{base}/game/upload`（mock 上游验证） |

#### 🟢 绿 — 实现
- AppState 的 `publish_upload_url` 改名/替换为基于 `ggp.base_url` 派生（或直接存 base_url，publish.rs 内部拼接）
- `resolve_play_url` 数据源换为 base_url，逻辑不变
- `main.rs`/`browse.rs` fixture 同步

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo clippy -p visp-daemon && cargo test --workspace`

#### ♻️ 重构
- 删除 `publish.upload_url` 之外的冗余传递路径

#### 📦 提交
`refactor(daemon): publish route consumes derived upload URL from [ggp] base_url`

## 步骤 4：前端升级检查 store（visp-web）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `check_empty_state_idle` | `needs_update=false` → status 保持 idle |
| 2 | `check_optional_update` | 有新版 + force_update=false → status=available，字段填充 |
| 3 | `check_required_update` | force_update=true 且 version/download_url 均非空 → status=required |
| 4 | `required_missing_download_url_invalid`（决策 C） | force_update=true 但 download_url=null → 视为无效，status=idle |
| 5 | `dismiss_only_optional` | available → dismiss 回 idle；required 态 dismiss 无效 |
| 6 | `check_network_error_silent` | fetch 抛错/非 JSON → 静默保持 idle，不抛出 |
| 7 | `optional_missing_download_url_button_disabled` | available 且 downloadUrl=null → 暴露可禁用按钮的状态 |

#### 🟢 绿 — 实现
- `stores/update.ts`（Pinia）：`status: idle|checking|available|required` + `version/downloadUrl/releaseNotes/forceUpdate`
- `check()`：走 `api/client.ts` 现有 fetch 封装；数据完整性校验按决策 C
- `dismiss()`：仅 available 态生效

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npm run test -- update && npm run typecheck`

#### 📦 提交
`feat(web): update-check store with data-completeness validation`

## 步骤 5：前端 UI 组件与接线（visp-web）

### 5a：打开下载链接 helper

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `tauri_env_uses_invoke` | 有 `__TAURI_INTERNALS__` → 调 `invoke('open_download_url')`（mock） |
| 2 | `browser_env_uses_window_open`（决策 2A） | 无 Tauri 环境 → `window.open(url, '_blank')` |
| 3 | `rejects_non_http_url` | 非 http/https 协议 → 不执行任何打开动作 |

#### 🟢 绿 — 实现
- `api/update.ts`（或并入 store）：`openDownloadUrl(url)` 环境检测 + 分支

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npm run test && npm run typecheck`

#### 📦 提交
`feat(web): openDownloadUrl helper with tauri/browser env branch`

### 5b：两种 UI 组件 + App.vue 接线

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 4 | `overlay_blocks_when_required` | status=required → 渲染全屏阻断层（z-100），含版本号/release_notes |
| 5 | `overlay_no_close_paths` | 阻断层无关闭按钮；Esc/遮罩点击/Tab 不关闭（键盘捕获拦截） |
| 6 | `overlay_update_button_opens_url` | 「立即更新」调用 openDownloadUrl |
| 7 | `modal_shown_when_available` | status=available → 可关闭弹窗，展示 release_notes |
| 8 | `modal_dismiss` | 「暂不更新」→ store.dismiss()，弹窗消失，本会话不再弹 |
| 9 | `idle_renders_nothing` | idle/checking → 两个组件均不渲染 |
| 10 | `main_triggers_check_once` | main.ts mount 后调用一次 store.check() |

#### 🟢 绿 — 实现
- `components/update/UpdateRequiredOverlay.vue`：全屏不透明遮罩 z-[100]，无关闭，捕获阶段拦截键盘，逻辑层兜底（`canSend`/审批面板/路由守卫判断 `status==='required'` 拒绝）
- `components/update/UpdateAvailableModal.vue`：复用 SelectionModal 惯例（遮罩+Esc 关闭）
- `App.vue` 挂载两组件；`main.ts` mount 后触发 `check()`
- 阻断期间后台任务照常（决策 3A，无需额外处理）

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npm run test && npm run typecheck && npm run build`

#### 📦 提交
`feat(web): update overlay & modal with full-block semantics`

## 步骤 6：Tauri 壳 open_download_url（visp-desktop）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `whitelist_allows_http_https` | http:// 与 https:// → 通过校验并调用 opener（mock/抽函数验证） |
| 2 | `whitelist_rejects_other_schemes` | `file://`、`javascript:`、无 scheme → 拒绝，不调用 opener |

#### 🟢 绿 — 实现
- `Cargo.toml` 加 `tauri-plugin-opener = "2"`；`lib.rs`/`daemon.rs` 注册插件
- 新增 command `open_download_url(url)`：白名单校验（http/https 前缀）→ opener 插件 Rust API 打开
- `capabilities/default.json` 加 opener 权限
- `tauri.conf.json`：省略 `version` 字段（决策 4C，由 Cargo.toml 推断）；验证失败则回退手动同步 0.5.6

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-desktop && cargo clippy -p visp-desktop && cargo build -p visp-desktop`

#### ♻️ 重构
- 白名单校验抽独立纯函数便于测试

#### 📦 提交
`feat(desktop): open_download_url command via tauri-plugin-opener with scheme whitelist`

## Wave 并行策略

### Wave 1：基础（2 个并行任务）
- 任务 A（Rust 配置）：步骤 1a → 1b
- 任务 B（Tauri 壳）：步骤 6（与 config 无文件交集，可先行）

### Wave 2：核心实现（2 个并行任务）
- 任务 A（Rust 后端）：步骤 2a → 2b（依赖步骤 1）
- 任务 B（前端 store）：步骤 4（仅依赖 API 契约，契约已定稿）

### Wave 3：集成（2 个并行任务）
- 任务 A（Rust 后端）：步骤 3（依赖步骤 1、2，同 crate 串行）
- 任务 B（前端 UI）：步骤 5a → 5b（依赖步骤 4）

### Wave 4：收尾（串行）
- 全量验证：`cargo test --workspace && cargo clippy --workspace && cd visp-web && npm run test && npm run build`
- 手动 E2E：本地起 ggp mock / 真实环境验证验收标准 1–7（设计文档 §7）

## 依赖关系总览

```
步骤1 (config) ──→ 步骤2 (daemon路由) ──→ 步骤3 (publish重构) ──→ Wave4 全量验证
                        │
步骤4 (web store) ──→ 步骤5 (web UI) ────┘（前端契约独立，集成靠 Wave4）
步骤6 (desktop) ────────────────────────┘
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | 2 | visp-config / visp-desktop | 1, 6 | 9 + 2 |
| 2 | 2 | visp-daemon / visp-web | 2, 4 | 9 + 7 |
| 3 | 2 | visp-daemon / visp-web | 3, 5 | 3 + 10 |
| 4 | 0 | 全仓 | 验证 | E2E 手册 |

## 备注

- **决策映射**：问题 1=C（强制更新需 version+download_url 双非空，否则空态）；问题 2=A（浏览器环境 window.open 兜底）；问题 3=A（后台任务不中断）；问题 4=C（tauri.conf version 省略，回退 A）；问题 5=A（tauri-plugin-opener）
- **回归风险点**：`publish.upload_url` 迁移影响现有配置文件（测试 1b#6–8 覆盖）；`AppState` 字段变更波及 browse.rs fixture（2a#2 覆盖）
- **不做**（设计 §6）：自动下载安装、版本持久化、轮询、semver 解析、TUI 接入、CSP 放开
- mock 上游用 axum 临时端口服务（visp-daemon 测试内已有 tokio，无需新增依赖）
