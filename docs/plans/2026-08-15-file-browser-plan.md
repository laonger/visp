# 文件浏览功能工作计划

## 概述

桌面版新增「文件浏览」功能：侧边栏顶部 tab 切换（会话列表 ↔ 文件浏览），文件浏览锁定当前会话项目目录，点击文件在右侧 w-3/5 抽屉预览（图片/文本/markdown）。同时将对话区 + 预览抽屉的 markdown 渲染从 markdown-it 迁移到 md4x（含 DOMPurify 消毒）。

**前置设计文档**：`docs/design/2026-08-15-file-browser-design.md`
**遵循 TDD**：红 → 绿 → 测试 → 类型检查 → 重构 → 提交

## 质量门（每个 commit 前）

| 检查项 | 命令 |
|---|---|
| Rust 测试 | `cargo test` |
| Rust lint | `cargo clippy --workspace -- -D warnings` |
| Rust fmt | `cargo fmt --check`（仅改动文件） |
| 前端测试 | `cd visp-web && npx vitest run` |
| 前端类型 | `cd visp-web && npx vue-tsc --noEmit` |

---

## 步骤 1：后端 files 路由（visp-daemon）

### 1a：files 路由 + 路径穿越防护 + kind 分类

#### 🔴 红 — 测试
新增 `crates/visp-daemon/src/http/routes/browse.rs` 内 `#[cfg(test)]` 测试 mod（files handler 的纯函数部分）：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | kind 分类：`main.js→text`、`logo.png→image`、`src→dir`、`data.bin→other` | 扩展名 → kind 映射 |
| 2 | text 扩展名全集：js/mjs/html/htm/md/markdown/css/json/txt | 全部归类 text |
| 3 | image 扩展名全集：png/jpg/jpeg/gif/svg/webp | 全部归类 image |
| 4 | 隐藏文件/目录跳过（`.git`、`.DS_Store`） | 列表过滤 |
| 5 | 目录排前、文件排后，各自按名称排序 | 排序规则 |
| 6 | 路径穿越：`../`、绝对路径、symlink 越界 → 拒绝 | canonicalize + starts_with 校验 |

#### 🟢 绿 — 实现
- `browse.rs` 新增 `files()` handler（`GET /api/sessions/{id}/files`）：查 session → 取 project_path → 校验相对路径（canonicalize + starts_with 防穿越）→ 枚举目录+文件 → kind 分类 → 排序。
- 新增类型 `ProjectFileEntry { name, path, kind }`、`ProjectFilesResult { current, parent, entries }`、`kind` 枚举值 dir/text/image/other。
- 抽取纯函数 `classify_kind(name) -> Kind`、`filter_and_sort(entries)` 便于单测。
- `mod.rs` 注册路由。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon browse` 与 `cargo clippy --workspace -- -D warnings`

#### 📦 提交
`feat(daemon): add project file browse route with traversal guard`

### 1b：preview MIME 补充

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `mime_type("x.md")` → `text/markdown` | md 扩展名 |
| 2 | `mime_type("x.markdown")` → `text/markdown` | markdown 扩展名 |
| 3 | `mime_type("x.txt")` → `text/plain` | txt 扩展名 |
| 4 | 既有类型回归：html/js/json/png 不变 | 不破坏现状 |

#### 🟢 绿 — 实现
`preview.rs` 的 `mime_type()` 补充 `md/markdown → text/markdown`、`txt → text/plain`。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon` 与 clippy

#### 📦 提交
`feat(daemon): add md/markdown/txt MIME types to preview`

---

## 步骤 2：markdown 渲染迁移（visp-web，md4x）

### 2a：md4x + DOMPurify 依赖与渲染核心

#### 🔴 红 — 测试
新增 `visp-web/src/utils/markdown.test.ts`：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | `renderMarkdown("# Hello")` 输出含 `<h1>Hello</h1>` | 基础渲染 |
| 2 | 表格/任务列表 GFM 渲染正确 | GFM 支持 |
| 3 | `<script>alert(1)</script>` 被消毒移除 | XSS：script 标签 |
| 4 | `<img src=x onerror=...>` 的 onerror 被移除 | XSS：事件属性 |
| 5 | `[x](javascript:alert(1))` 链接被消毒 | XSS：javascript 协议 |
| 6 | 代码块含 `&lt;script&gt;` 文本（不执行） | 代码块内转义 |
| 7 | `init()` 完成前调用不崩溃（返回安全兜底） | 异步初始化 |
| 8 | 现有渲染回归：粗体/斜体/链接 target=_blank | 行为兼容 |

#### 🟢 绿 — 实现
- `package.json` 新增 `md4x` + `dompurify`（+ `@types/dompurify`）。
- 重构 `visp-web/src/utils/markdown.ts`：
  - `import { init, renderToHtml } from 'md4x'`，模块加载时 `init()`（standalone WASM，浏览器自动选型）。
  - `renderMarkdown(text)` → `renderToHtml` 结果经 `DOMPurify.sanitize` 再返回。
  - 代码高亮：保留 highlight.js 作为 `highlighter` 选项（`renderToHtml(code, { highlighter })`）。
  - 链接 `target=_blank`：DOMPurify 后处理或钩子（保持现状行为）。
- 提供 `isMarkdownReady()` 或初始化 promise，未就绪时兜底返回转义文本。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/utils/markdown.test.ts` 与 `npx vue-tsc --noEmit`

#### 📦 提交
`feat(web): migrate markdown rendering to md4x with DOMPurify`

### 2b：对话区组件适配

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | AssistantMessage 渲染含 GFM 表格/代码高亮 | 最终消息 |
| 2 | StreamingText 流式渲染 md4x（节流不变） | 流式输出 |
| 3 | 对话区 XSS：注入 `<script>` 不执行 | 安全回归 |

#### 🟢 绿 — 实现
- `AssistantMessage.vue` / `StreamingText.vue` 适配新 `renderMarkdown`（异步 init 完成后渲染；若未就绪显示原文或加载态）。
- 保持现有节流/光标逻辑不变。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/components/chat/` 与 `vue-tsc`

#### 📦 提交
`feat(web): adapt chat components to md4x rendering`

---

## 步骤 3：前端文件浏览 UI（visp-web）

### 3a：AppLayout tab 切换 + FileBrowserSidebar

#### 🔴 红 — 测试
新增 `visp-web/src/components/sidebar/FileBrowserSidebar.test.ts` 与 AppLayout 测试更新：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | tab 切换：会话列表 ↔ 文件浏览互斥显示 | 视图切换 |
| 2 | 无选中会话：文件浏览显示空态提示 | 空态 |
| 3 | 有会话：加载项目根目录列表 | 数据加载 |
| 4 | 点击目录进入子目录、`parent` 显示「上级」按钮 | 导航 |
| 5 | 会话切换时重置到项目根 | 重置 |
| 6 | 点击 text/image 文件触发预览事件 | 打开预览 |
| 7 | 点击 other 文件提示不可预览 | 不支持 |

#### 🟢 绿 — 实现
- `AppLayout.vue`：侧边栏顶部加 tab 切换条（会话列表 | 文件浏览），用 ref 状态切换渲染 `SessionSidebar` / `FileBrowserSidebar`（v-show 保状态）。
- 新增 `FileBrowserSidebar.vue`：读 `route.params.id` → `fetchSession` 拿 project_path → `fetchProjectFiles(id, relPath)` 渲染目录+文件列表（目录行可进入、文件行按 kind 显示图标、other 点击 toast 提示）。
- `client.ts` + `types.ts`：新增 `fetchProjectFiles()` + `ProjectFilesResult`/`ProjectFileEntry` 类型。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/components/sidebar/` 与 `vue-tsc`

#### 📦 提交
`feat(web): add sidebar tab switch and file browser`

### 3b：FilePreviewDrawer

#### 🔴 红 — 测试
新增 `visp-web/src/components/chat/FilePreviewDrawer.test.ts`：

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 图片文件：`<img>` src 指向 preview URL | 图片预览 |
| 2 | 文本文件：fetch 内容渲染 `<pre>` | 文本预览 |
| 3 | md/markdown：走 `renderMarkdown` 富文本渲染 | md 预览 |
| 4 | 关闭按钮隐藏抽屉 | 关闭 |
| 5 | 文件内容加载失败显示错误 | 错误态 |

#### 🟢 绿 — 实现
- 新增 `FilePreviewDrawer.vue`：右侧划出（`w-3/5 border-l`），Header 文件名 + 关闭；图片用 `<img :src="previewUrl">`，文本 fetch 后按 kind 渲染（md 用 markdown 渲染，其余 `<pre>`）。
- 挂在 `SessionPage.vue`（与 GamePreviewDrawer 同层），接收选中文件事件。

#### 🧪 测试 → 🔍 类型检查
`cd visp-web && npx vitest run src/components/chat/FilePreviewDrawer.test.ts` 与 `vue-tsc`

#### 📦 提交
`feat(web): add file preview drawer with image/text/markdown`

---

## Wave 并行策略

### Wave 0：后端地基（1 个任务，串行）
任务 A: 1a → 1b（files 路由 + MIME，前端依赖它）

### Wave 1：md4x 渲染迁移（1 个任务，串行）
任务 B: 2a → 2b（渲染核心 + 对话区适配，UI 组件依赖它）

### Wave 2：前端 UI（2 个任务，可并行——文件不重叠）
任务 C: 3a（AppLayout + FileBrowserSidebar + client.ts，文件：AppLayout.vue、FileBrowserSidebar.vue、client.ts、types.ts）
任务 D: 3b（FilePreviewDrawer，文件：FilePreviewDrawer.vue、SessionPage.vue）

> ⚠️ 任务 C 与 D 有文件重叠风险：两者都可能改 SessionPage.vue（D 挂抽屉）与 client.ts（C 加 API）。实际执行时**串行执行 C → D**，或在任务 C 完成后由同一 fixer 续做 D（共享上下文）。

## 依赖关系总览

```
1a files 路由 ──► 1b MIME
                    │
                    ▼
              2a md4x 渲染核心 ──► 2b 对话区适配
                                      │
                                      ▼
                             3a 侧边栏+tab  ──►  3b 预览抽屉（串行，共享 SessionPage/client.ts）
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|---|---|---|---|---|
| 0 | 1 | visp-daemon | 1a、1b | 6 + 4 = 10 |
| 1 | 1 | visp-web | 2a、2b | 8 + 3 = 11 |
| 2 | 1 | visp-web | 3a、3b | 7 + 5 = 12 |

## 备注

- **md4x 安全是重点**：DOMPurify 消毒必须在 `v-html` 前，测试用例 2a-3/4/5 锁定。
- **异步 init**：`init()` 是 WASM 异步加载，测试需 mock 或等待；组件未就绪时兜底显示原文。
- **路径穿越**：后端 files 路由用 canonicalize + starts_with（与 preview.rs 一致），测试 1a-6 锁定。
- **已知不做**：新建/删除/重命名文件、全盘浏览、文件上传。
- **依赖新增**：`md4x`、`dompurify`（前端）；移除 `markdown-it`、`@types/markdown-it`（迁移后清理）。
