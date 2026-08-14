# 文件链接点击跳转预览工作计划

## 概述

assistant 回复中的项目文件链接点击后：切换到文件浏览 tab → 定位到文件所在目录 → 打开预览抽屉。系统提示词约定 `[文件名](相对路径)` 链接格式，前端拦截项目内链接。

**前置设计文档**：`docs/design/2026-08-15-file-link-click-design.md`
**遵循 TDD**：红 → 绿 → 测试 → 类型检查 → 重构 → 提交

## 质量门（每个 commit 前）

| 检查项 | 命令 |
|---|---|
| Rust 测试 | `cargo test` |
| Rust lint | `cargo clippy --workspace -- -D warnings` |
| Rust fmt | `cargo fmt --check` |
| 前端测试 | `cd visp-web && npx vitest run` |
| 前端类型 | `cd visp-web && npx vue-tsc --noEmit` |

---

## 步骤 1：projectPath 纯函数（前端地基）

### 1a：utils/projectPath.ts

#### 🔴 红 — 测试
新建 `visp-web/src/utils/projectPath.test.ts`：

| # | 测试用例 |
|---|---|
| 1 | `resolveInProject('/proj', 'src/main.js')` → `{ relPath: 'src/main.js' }`（相对路径） |
| 2 | `resolveInProject('/proj', 'src/main.js?x=1#L10')` → 剥离 query/anchor → `src/main.js` |
| 3 | `resolveInProject('/proj', '/proj/src/main.js')` → 绝对路径在项目内 → `src/main.js` |
| 4 | `resolveInProject('/proj', '/other/main.js')` → 绝对路径不在项目内 → null |
| 5 | `resolveInProject('/proj', 'src/../main.js')` → `..` 归一化 → `main.js` |
| 6 | `resolveInProject('/proj', '../outside.js')` → `..` 越出根 → null |
| 7 | `resolveInProject('/proj', '')` 或 `'.'` → null（无有效文件） |
| 8 | `resolveInProject(null, 'src/main.js')` → null（无项目上下文） |
| 9 | `inferKind('main.js')` → 'text'；`logo.png` → 'image'；`data.bin` → 'other' |

#### 🟢 绿 — 实现
- `normalizeRelPath(projectPath, raw)`：剥离 query/anchor → 绝对路径 strip_prefix / 相对路径分段归一化（`.`/`..`/空段，`..` 越界 null）→ 返回相对路径或 null
- `resolveInProject(projectPath, raw)`：包装 normalize，返回 `{ relPath }` 或 null
- `inferKind(name)`：前端扩展名分类（text/image/other，与后端 browse classify 对齐）

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/utils/projectPath.test.ts` 与 `npx vue-tsc --noEmit`

#### 📦 提交
`feat(web): add project path resolution utilities`

---

## 步骤 2：store 状态与跳转链路

### 2a：chat store 缓存 projectPath

#### 🔴 红 — 测试
扩展 `visp-web/src/stores/chat.test.ts`：

| # | 测试用例 |
|---|---|
| 1 | ensureSession 后 `projectPath` 被设置为会话的 project_path |
| 2 | 切换会话时 projectPath 更新 |
| 3 | 初始 projectPath 为 null |

（测试需 mock `fetchSession`/`fetchSessionMessages`——参考 chat.test.ts 现有 mock 模式）

#### 🟢 绿 — 实现
`stores/chat.ts`：
- state 加 `projectPath: null as string | null`
- ensureSession 里 `fetchSession(sessionId)` 拿 `project_path` 缓存（与 fetchSessionMessages 并行或顺序均可，失败不阻塞主流程）
- 切换会话（switchSession/reset）时更新/清空

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/stores/chat.test.ts` 与 vue-tsc

#### 📦 提交
`feat(web): cache session project_path in chat store`

### 2b：fileBrowser store 增加 view/openPath

#### 🔴 红 — 测试
扩展 `visp-web/src/stores/fileBrowser.test.ts`（若不存在则新建）：

| # | 测试用例 |
|---|---|
| 1 | `switchView('files')` 后 view 更新 |
| 2 | `openPath('src/main.js', 'main.js')` → view='files' + pendingDir='src' + previewFile={path:'src/main.js', name:'main.js', kind:'text'} |
| 3 | `openPath('main.js', 'main.js')`（根目录文件）→ pendingDir='' |
| 4 | `openPath('a/b/c.md', 'c.md')` → pendingDir='a/b' + kind='text'（md） |
| 5 | `closePreview` 清空 previewFile（view 不变） |

#### 🟢 绿 — 实现
`stores/fileBrowser.ts`：
- state：`view: 'sessions' \| 'files'`、`pendingDir: string \| null`（默认 null）
- actions：`switchView(v)`、`openPath(relPath, name)`（切 view + 算 dir + 设 previewFile + inferKind）
- `closePreview` 保持 view 不变

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/stores/fileBrowser.test.ts` 与 vue-tsc

#### 📦 提交
`feat(web): add view switch and openPath to file browser store`

---

## 步骤 3：UI 接线

### 3a：AppLayout view 状态改由 store 驱动

#### 🔴 红 — 测试
扩展 `visp-web/src/components/layout/AppLayout.test.ts`：

| # | 测试用例 |
|---|---|
| 1 | tab 按钮点击仍切换视图（写 store） |
| 2 | `store.switchView('files')` 后文件浏览 tab 激活（store 驱动渲染） |
| 3 | `store.openPath(...)` 后自动切到文件浏览 tab |

#### 🟢 绿 — 实现
`AppLayout.vue`：`view` ref 替换为 `fileBrowserStore.view`（`storeToRefs`），tab 按钮点击调 `fileBrowserStore.switchView`。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/components/layout/` 与 vue-tsc

#### 📦 提交
`feat(web): drive sidebar tab state from file browser store`

### 3b：FileBrowserSidebar 支持 pendingDir 定位

#### 🔴 红 — 测试
扩展 `visp-web/src/components/sidebar/FileBrowserSidebar.test.ts`：

| # | 测试用例 |
|---|---|
| 1 | `store.pendingDir = 'src'` → 组件加载 `src` 目录 |
| 2 | pendingDir 消费后清空（不重复加载） |
| 3 | pendingDir 为 null 时正常加载根目录 |

#### 🟢 绿 — 实现
`FileBrowserSidebar.vue`：读 `fileBrowserStore.pendingDir`，watch 到非 null 时 `loadDir(pendingDir)` 并清空。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/components/sidebar/FileBrowserSidebar.test.ts` 与 vue-tsc

#### 📦 提交
`feat(web): position file browser to pending directory`

### 3c：markdown 点击拦截

#### 🔴 红 — 测试
扩展 `visp-web/src/utils/markdown.test.ts`（handleCodeCopyClick 相关）：

| # | 测试用例 |
|---|---|
| 1 | 项目内相对链接点击 → 不调 window.open，调 fileBrowserStore.openPath |
| 2 | 外部 URL（https）点击 → window.open（现状保持） |
| 3 | 越界路径（`../`）点击 → 不拦截（保持默认/现状） |
| 4 | 无 projectPath 时 → 不拦截 |
| 5 | 非链接点击（代码复制按钮）→ 复制逻辑不受影响 |

#### 🟢 绿 — 实现
`utils/markdown.ts` `handleCodeCopyClick`：
- `anchor` 命中且 href 非协议链接 → `resolveInProject(chatStore.projectPath, rawHref)`
  - 命中 → preventDefault + `fileBrowserStore.openPath(relPath, 文件名)`
  - 未命中 → 不 preventDefault（回退现状：target=_blank 由 openLinksInNewTab 已加）

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/utils/markdown.test.ts` 与 vue-tsc

#### 📦 提交
`feat(web): open project file links in file browser preview`

---

## 步骤 4：后端 prompt 约定

### 4a：prompt.rs 文件链接格式约定

#### 🔴 红 — 测试
`crates/visp-config/src/prompt.rs` 测试：

| # | 测试用例 |
|---|---|
| 1 | DEFAULT_SYSTEM_PROMPT 含文件链接约定（如 "relative/path" 或 "\[filename\]" 相关关键字） |
| 2 | 现有 prompt 测试不回归 |

#### 🟢 绿 — 实现
`prompt.rs` 的 DEFAULT_SYSTEM_PROMPT Constraints 区追加约定（英文，保持 prompt 风格）：

```
- When referencing a project file, link it as `[filename](relative/path/from/project/root)`.
  Only link files that actually exist in the project. Do not use this form for external URLs.
```

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config` 与 clippy

#### 📦 提交
`feat(prompt): instruct model to link project files as relative markdown links`

---

## Wave 并行策略

### Wave 0：纯函数地基（1 任务，串行）
任务 A: 1a（projectPath 纯函数，其余步骤依赖）

### Wave 1：store 状态（2 任务，文件不重叠，可并行）
任务 B: 2a（chat store projectPath，文件：chat.ts、chat.test.ts）
任务 C: 2b（fileBrowser store view/openPath，文件：fileBrowser.ts、fileBrowser.test.ts）

### Wave 2：UI 接线（串行——共享 AppLayout/markdown.ts）
任务 D: 3a → 3b → 3c（AppLayout → FileBrowserSidebar → markdown 拦截，逐步依赖）

### Wave 3：后端 prompt（独立，可与 Wave 2 并行）
任务 E: 4a（prompt.rs，文件独立）

## 依赖关系总览

```
1a projectPath 纯函数
   │
   ├─► 2b fileBrowser store ──► 3a AppLayout ──► 3b Sidebar 定位
   │                              │
   └─► 2a chat store projectPath ─┴──► 3c markdown 拦截
                                          │
                                    4a prompt（独立，可并行）
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|---|---|---|---|---|
| 0 | 1 | visp-web utils | 1a | 9 |
| 1 | 2 | visp-web stores | 2a、2b | 3 + 5 = 8 |
| 2 | 1 | visp-web UI | 3a、3b、3c | 3 + 3 + 5 = 11 |
| 3 | 1 | visp-config | 4a | 2 |

## 备注

- **href 取原始值**：`anchor.href` 会被浏览器解析为绝对 URL，必须用 `anchor.getAttribute('href')` 取原始相对路径。
- **target=_blank 冲突**：openLinksInNewTab 已给所有 `<a>` 加 target=_blank；项目内链接点击被 preventDefault 拦截，不触发新窗口，无冲突。
- **不预检存在性**：打开预览时 FilePreviewDrawer 404 兜底，拦截前不做额外请求。
- **已知不做**：结构化 `<file:>` 标记、文件存在性预检、非链接文本的路径识别。
