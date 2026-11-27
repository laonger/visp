# 客户端升级检查功能设计

> 状态：初稿（待审阅）
> 日期：2026-11-28
> 依据：ggp/docs/api/client-version.md（`GET {BASE}/client-version/latest`）

## 1. 目标

客户端启动（或进入主界面）时检查线上最新版本：有新版本则弹窗提示；**强制更新时客户端被完全阻断——除「立即更新」外不能进行任何其他操作**；请求失败静默跳过，不影响正常使用。

对应服务端接口（无需鉴权，字符串全等比较版本，空态返回 200 + 全 null 字段）：

- 有新版本且 `force_update == true` → 不可关闭的全屏阻断层，仅「立即更新」
- 有新版本且 `force_update == false` → 可关闭的提示弹窗（展示 release_notes），「立即更新」/「暂不更新」
- `needs_update == false` 或 `version == null`（空态）→ 不提示
- 非 200 / 超时 → 静默忽略

## 2. 模块划分

| 模块 | 职责 | 改动性质 |
|---|---|---|
| `visp-daemon`（HTTP 路由） | 新增 `GET /api/client-version/latest` 代理：转发到 ggp 服务端，附加 `current_version`，缓存 5 分钟 | 后端新增 |
| `visp-config`（DaemonConfig） | 新增 `[ggp]` 配置节：`base_url`（ggp 服务端基址，发布上传与升级检查共用）；`publish.upload_url` 改为由 `base_url` 拼接派生（含向后兼容迁移） | 后端配置新增/改造 |
| `visp-web`（前端） | 升级检查 store + 两种 UI（阻断层 / 可关闭弹窗）+ 启动时触发 | 前端新增 |
| `visp-desktop`（Tauri 壳） | 「立即更新」动作：用系统默认浏览器打开 `download_url`（新增一个 Tauri command） | 壳层新增 |
| `tauri.conf.json` | 无需改 CSP（前端只访问本地 daemon，`127.0.0.1:*` 已放行） | 不改 |

### 2.1 为什么由 daemon 代理，而不是前端直连 ggp

1. **CSP 限制**：Tauri CSP 目前只放行 `connect-src 'self' http://127.0.0.1:* ws://127.0.0.1:*`；前端直连外部 HTTPS 需要放开 CSP，扩大攻击面。
2. **复用现有模式**：daemon 已有 reqwest + `no_proxy` 外部请求先例（publish 上传），代理实现成本低。
3. **统一缓存**：服务端响应头 `Cache-Control: public, max-age=300`，daemon 侧做 5 分钟进程内缓存，前端重复触发检查不会打爆 ggp。
4. **TUI 同源**：将来 `visp-tui` 也可通过同一 daemon HTTP 接口接入，无需重复实现。

### 2.2 版本号基准（现状问题，需先统一）

现状三处版本号不一致：workspace `Cargo.toml` = 0.5.6、`tauri.conf.json` = 0.5.1、`visp-web/package.json` = 0.0.0。

设计决策：**客户端版本号以 Rust workspace 版本（`env!("CARGO_PKG_VERSION")`）为唯一基准**，daemon 代理请求时自动把它作为 `current_version` 附加到 ggp 请求。前端不自行判断版本，只消费 daemon 返回的 `needs_update`。

`tauri.conf.json` 版本同步（决策：问题 4 选 C，退回 A 兜底）：优先省略 `tauri.conf.json` 的 `version` 字段，由 Tauri 2 自动从 `Cargo.toml` 推断（单一来源自动生效）；实施时验证，若不可行则手动同步并约定发版时同步。

## 3. 各模块详细设计

### 3.1 `visp-config`：`[ggp]` 配置节（base_url 单一来源）

`DaemonConfig` 新增 `GgpSection`：

- `base_url: Option<String>` — ggp 服务端基址（如 `https://your-host/api`）。**发布上传与升级检查共用的单一来源**，未配置 = 两个功能整体关闭。

派生规则（配置层提供，daemon 各路由消费）：

- 上传接口：`{base_url}/game/upload`（替代原 `publish.upload_url` 手工配置）
- 版本检查：`{base_url}/client-version/latest`
- 试玩地址解析：`resolve_play_url` 改为基于 `base_url` 提取 scheme://host 拼接（原逻辑不变，数据源换成 base_url）

**向后兼容迁移**：旧配置文件里已有 `[publish] upload_url`（完整上传地址）。加载时若 `ggp.base_url` 未配置且 `publish.upload_url` 已配置 → 去掉尾部 `/game/upload` 后缀推导出 `base_url`（推导失败则忽略并记 warn）；`publish.upload_url` 字段保留但标记 deprecated，仅用于迁移推导，新配置不再写它。`[ggp] base_url` 显式配置时优先。

其余参数（挂在 `[ggp]` 节下）：

- `timeout_secs: u64`（默认 5）— 请求 ggp 的超时。
- `cache_secs: u64`（默认 300）— 版本检查进程内缓存时长，与服务端 `max-age=300` 对齐。

### 3.2 `visp-daemon`：代理路由

新增路由 `GET /api/client-version/latest`（注册于现有 routes/mod.rs）：

- 请求：可选 query `current_version`（前端一般不传，daemon 默认用自身编译期版本；也允许显式传入覆盖，便于测试与调试）。
- 行为：
  1. 查进程内缓存（key 含 `current_version`），命中且未过期直接返回。
  2. 未命中 → 用 reqwest（`no_proxy`）请求 `{base_url}/client-version/latest?current_version=...`，超时按配置。
  3. ggp 返回 200 → 透传 JSON body，并记录缓存时间戳。
  4. ggp 非 200 / 超时 / 网络错误 → **daemon 自身也返回 200 + 空态结构**（全 null + `needs_update: false`），使前端逻辑单轨化：前端永远拿到可解析的 JSON，"检查失败"与"无版本"对前端是同一形态。daemon 侧记 warn 日志。
- `ggp.base_url` 未配置时：同样返回空态结构（功能关闭 = 无版本信息）。

### 3.3 `visp-web`：升级检查 store 与 UI

**Store（Pinia，如 `stores/update.ts`）**，状态字段：

- `status`: `idle | checking | available | required` — `required` 即强制更新阻断态
- `version / downloadUrl / releaseNotes / forceUpdate` — 来自响应
- 行为：
  - `check()`：调 `GET /api/client-version/latest`（走现有 `api/client.ts` fetch 封装）。`needs_update == true && version 非空` → 填充状态；`force_update == true` → `status = required`。空态/失败 → 保持 `idle`，静默。
- **数据完整性校验（决策：问题 1 选 C）**：`force_update == true` 但 `download_url` 为 null → 视为无效响应，整体按空态处理（保持 `idle`，不提示）。即强制更新提示要求 `version` 与 `download_url` 同时非空；可选更新（`force_update == false`）仅要求 `version` 非空，`download_url` 为 null 时「立即更新」按钮禁用。
  - `dismiss()`：仅 `force_update == false` 时允许，回到 `idle`。
  - 触发时机：`main.ts` mount 之后调用一次（进入主界面即检查）；不做轮询（服务端缓存 5 分钟 + 无推送通道，轮询收益低，见"不做什么"）。

**UI 组件（两个）**：

1. `UpdateRequiredOverlay.vue` — 强制更新阻断层：
   - 挂在 `App.vue` 最顶层（`z-index` 高于现有全部模态 z-50，如 z-[100]），全屏不透明遮罩，**无关闭按钮、无 Esc 处理、无 `@click.self` 关闭、遮罩不可穿透点击**。
   - 内容：版本号、release_notes、「立即更新」按钮。
   - 阻断语义（三层兜底）：
     a. 视觉层：全屏不透明覆盖，用户看不到也点不到下层任何 UI；
     b. 事件层：遮罩 `@click.stop`/阻止冒泡 + 捕获阶段拦截键盘事件（Esc/Tab/Enter 不下传）；
     c. 逻辑层：关键入口兜底判断 `updateStore.status === 'required'` 时拒绝动作（消息发送 `canSend`、工具审批面板、路由跳转守卫），防止未来有人把遮罩 z-index 改低或移除时阻断失效。
   - 「立即更新」→ 打开 `download_url`（决策：问题 2 选 A）：Tauri 环境走 `invoke('open_download_url')`（协议白名单校验在 command 侧）；非 Tauri 环境（纯浏览器）用 `window.open(url, '_blank')` 兜底。打开后应用保持阻断态（用户可能取消下载），不做自动退出。
   - 阻断语义仅针对用户输入（决策：问题 3 选 A）：已在运行的后台生成任务（WS 推送中）不中断、照常完成并写入会话，结果不丢失；阻断层只拦截用户发起新操作。
2. `UpdateAvailableModal.vue` — 可选更新弹窗：
   - 复用现有模态惯例（遮罩 + 居中面板 + Esc 关闭，参照 `SelectionModal.vue`）。
   - 内容：新版本号、release_notes、按钮「立即更新」/「暂不更新」。
   - 「暂不更新」→ `dismiss()`；本次会话内不再提示（不持久化"跳过此版本"，见"不做什么"）。

### 3.4 `visp-desktop`：打开下载链接

新增 Tauri command `open_download_url(url: String)`：

- 校验 url 必须以 `http://` 或 `https://` 开头（防注入任意协议），然后用系统默认浏览器打开。
- 打开方式选型（决策：问题 5 选 A）：采用官方 `tauri-plugin-opener` 插件（Cargo + npm 两侧引入，capability 配置 opener 权限），跨平台细节由插件处理；协议白名单校验放在调用前逻辑中。
- 前端两个 UI 的「立即更新」都经由该 command；纯浏览器环境（无 `window.__TAURI_INTERNALS__`）不走 command，直接 `window.open`。

## 4. 依赖关系

```
visp-web ──fetch──> visp-daemon (HTTP /api/client-version/latest)
                        │ reqwest(no_proxy)
                        ▼
                    ggp 服务端 {BASE}/client-version/latest
visp-web ──invoke──> visp-desktop (open_download_url) ──> 系统浏览器
visp-config <──读取── visp-daemon ([ggp] 配置节)
```

- `visp-web` 不依赖 ggp 地址，只认识本地 daemon。
- `visp-desktop` 不参与版本判断，只提供"打开 URL"能力。

## 5. 核心数据流

```
启动
  └─ visp-web main.ts mount
       └─ updateStore.check()
            └─ GET 127.0.0.1:{port}/api/client-version/latest
                 └─ daemon：缓存未命中 → GET {BASE}/client-version/latest?current_version={pkg_version}
                      ├─ 200 有新版 → 透传 → 前端
                      │     ├─ force_update=true  → UpdateRequiredOverlay（全阻断）
                      │     └─ force_update=false → UpdateAvailableModal（可关闭）
                      ├─ 200 空态/needs_update=false → 前端 idle，不提示
                      └─ 非200/超时 → daemon 返回空态 → 前端 idle，不提示
```

## 6. 不做什么

- **不做自动下载/静默安装**：仅跳转浏览器下载，安装由用户手动完成。
- **不做版本持久化/「跳过此版本」记忆**：每次启动都检查；可选更新被"暂不更新"后仅本次会话不再提示。
- **不做轮询**：仅启动时检查一次（若未来需要"运行中发现新版本"，另行扩展）。
- **不做 semver 解析**：与服务端一致，字符串全等比较（由服务端 `needs_update` 承担，客户端不自算）。
- **不改 `visp-tui`**：TUI 客户端本次不接入（架构上 daemon 代理已为其预留同一接口，后续可单独设计）。
- **不放开 CSP**：前端不直连 ggp。

## 7. 验收标准

1. `ggp.base_url` 未配置（且无法从旧 `publish.upload_url` 推导）时，客户端启动与现状完全一致，无任何升级相关 UI。
2. ggp 返回 `needs_update=false` 或空态 → 无任何提示。
3. `force_update=true` 且有新版本（`version` 与 `download_url` 均非空，否则按空态不提示）：
   - 全屏阻断层出现，无法通过 Esc、点击遮罩、Tab、路由跳转、发送消息等任何方式绕过；
   - 唯一可用动作是「立即更新」，点击后系统浏览器打开 `download_url`；
   - 阻断层持续存在直到应用退出。
4. `force_update=false` 且有新版本：弹窗展示版本号与 release_notes，可「立即更新」或「暂不更新」；「暂不更新」后本次会话不再弹。
5. ggp 不可达/超时/非 200：无提示、无报错 UI、启动流程不受影响；daemon 日志有 warn。
6. 5 分钟内重复调用检查接口，daemon 不重复请求 ggp（缓存命中）。
7. `download_url` 非 http/https 协议时不执行打开动作。
