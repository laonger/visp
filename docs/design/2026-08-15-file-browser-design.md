# 文件浏览功能设计

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-daemon（后端路由）、visp-web（前端侧边栏 + 预览抽屉）

## 1. 需求概述

桌面版（visp-web）侧边栏新增「文件浏览」视图，与「会话列表」通过顶部 tab 切换：

1. 文件浏览锁定在**当前选中会话的项目目录**内（不能越出项目目录）。
2. 侧边栏展示项目目录树：可进入子目录、返回上级、浏览文件列表。
3. 点击文件在**对话区右侧划出预览抽屉**，支持：
   - 图片文件（png / jpg / jpeg / gif / svg / webp）
   - 文本文件（js / mjs / html / htm / md / markdown / css / json / txt）
4. 会话列表 ↔ 文件浏览通过**侧边栏顶部 tab 切换**。

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 浏览根目录 | 锁定当前会话 `project_path`，不可越出 |
| 文件预览 | 图片 + 文本文件；抽屉从对话区右侧划出 |
| 切换方式 | 侧边栏顶部 tab 切换 |
| 预览抽屉宽度 | `w-3/5`（大面板式，与 GamePreviewDrawer 一致） |
| 新建文件/目录 | 不支持（仅浏览 + 预览） |
| markdown 渲染 | 使用 **md4x**（unjs）库，预览抽屉与对话区共用同一套渲染逻辑 |

> **markdown 渲染技术选型**：从 markdown-it@15 迁移到 **md4x**（`github.com/unjs/md4x`）。
> - 优势：比 markdown-it 快 ~8x（WASM）；GFM 完整（表格/任务列表/strikethrough/autolinks/alerts）；`heal()` 可实时修复 LLM 流式输出中不完整的 markdown；浏览器 WASM 版 ~100KB gzip。
> - **安全注意**：md4x 默认**不转义 raw HTML、不拦截 `javascript:` 链接**（实测确认），必须在前端加 **DOMPurify** 消毒后再 `v-html` 注入。
> - 需要异步初始化：WASM 版 `await init()`（浏览器 bundle 自动选择 standalone WASM）。

## 2. 架构概览

```
┌──────────────────────────────────────────────────────────┐
│                    AppLayout.vue                          │
│  ┌─────────────────────┐  ┌────────────────────────────┐ │
│  │  侧边栏 w-64        │  │  主内容区                  │ │
│  │  ┌─────────────────┐│  │  ┌──────────────────────┐ │ │
│  │  │ Tab 切换条       ││  │  │  ChatTimeline        │ │ │
│  │  │ [会话] [文件]    ││  │  │                      │ │ │
│  │  ├─────────────────┤│  │  └──────────────────────┘ │ │
│  │  │ 会话列表 或      ││  │  ┌──────────────────────┐ │ │
│  │  │ 文件浏览器       ││  │  │  FilePreviewDrawer   │ │ │
│  │  │ (二者互斥)       ││  │  │ (右侧划出，仅预览时)  │ │ │
│  │  └─────────────────┘│  │  └──────────────────────┘ │ │
│  └─────────────────────┘  └────────────────────────────┘ │
└──────────────────────────────────────────────────────────┘

数据流：
SessionPage → AppLayout（tab 状态）
  ├─ 会话 tab → SessionSidebar（现状，不动）
  └─ 文件 tab → FileBrowserSidebar
                    ├─ 当前会话 project_path（fetchSession）
                    ├─ GET /api/sessions/{id}/files?path=<相对路径> → 目录+文件列表
                    └─ 点击文件 → 打开 FilePreviewDrawer
                                  ├─ 图片：<img src="/api/sessions/{id}/preview/<rel>">
                                  └─ 文本：fetch 同 URL → 渲染内容
```

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-daemon / browse.rs | **新增** `files()` handler：项目内目录浏览，返回目录 + 文件条目（含类型分类），锁定 `project_path`，路径穿越防护 |
| visp-daemon / preview.rs | **复用** `preview_file`：文件内容服务（图片/文本），已具备 canonicalize 防护 + MIME 映射；补 `md/markdown/txt` MIME |
| visp-daemon / routes/mod.rs | 注册新路由 `GET /api/sessions/{id}/files` |
| visp-web / AppLayout.vue | 侧边栏内新增顶部 tab 切换条（会话列表 / 文件浏览），切换渲染两个子组件 |
| visp-web / FileBrowserSidebar.vue | **新增**：文件浏览器侧边栏（当前路径、上级按钮、目录+文件列表、点击目录进入、点击文件触发预览） |
| visp-web / FilePreviewDrawer.vue | **新增**：右侧预览抽屉（图片 / 文本 / markdown 渲染、关闭按钮） |
| visp-web / api/client.ts + types.ts | 新增 `fetchProjectFiles()` API 调用 + `ProjectFileEntry` 类型 |

## 4. 接口设计

### 4.1 目录浏览（后端新增）

`GET /api/sessions/{id}/files?path=<相对路径>`

- `path` 缺省为项目根（`""` 或 `/`）；必须是相对于 `project_path` 的**相对路径**（前端永远不传绝对路径）。
- 校验：`canonicalize()` 后必须 `starts_with(canonical(project_path))`，否则 403；不存在 404；非目录 400。
- 响应：

```json
{
  "current": "src",
  "parent": "",
  "entries": [
    { "name": "components", "path": "src/components", "kind": "dir" },
    { "name": "main.js", "path": "src/main.js", "kind": "text" },
    { "name": "logo.png", "path": "src/logo.png", "kind": "image" }
  ]
}
```

- `kind` 枚举：`dir` / `text` / `image` / `other`。
  - `text`：js / mjs / html / htm / md / markdown / css / json / txt
  - `image`：png / jpg / jpeg / gif / svg / webp
  - `other`：其余（前端显示但不可预览，点击提示不支持）
- 隐藏文件/目录（`.` 开头）跳过，目录排前、文件在后，各自按名称排序。

### 4.2 文件内容（复用现有端点）

`GET /api/sessions/{id}/preview/{*file_path}`（已存在）

- 图片：前端直接 `<img :src>` 加载。
- 文本：前端 `fetch` 该 URL 拿纯文本渲染。
- **后端改动**：`mime_type()` 补充 `md/markdown → text/markdown`、`txt → text/plain`、`css → text/css`（已有）、`json → application/json`（已有）。

### 4.3 前端 API

```ts
// client.ts
fetchProjectFiles(sessionId: string, relPath?: string): Promise<ProjectFilesResult>
```

## 5. 前端交互流程

1. **切换 tab**：AppLayout 侧边栏顶部两个 tab（会话列表 | 文件浏览）。切换不丢失各自状态（组件用 `v-show` 或 keep-alive）。
2. **进入文件浏览**：
   - 读取当前路由 `:id` → `fetchSession(id)` 拿 `project_path` → `fetchProjectFiles(id)` 加载根目录。
   - 无选中会话 → 显示空态提示「请先选择一个会话」。
   - 会话切换时重置到根目录。
3. **浏览**：
   - 目录行：点击进入（`fetchProjectFiles(id, path)`）；`parent` 非空显示「上级」按钮。
   - 文件行：`kind === 'image' | 'text'` 可点击 → 打开预览抽屉；`other` 点击提示「暂不支持预览」。
4. **预览抽屉**：
   - 从右侧划出（复用 GamePreviewDrawer 的布局风格：`w-3/5 border-l`）。
   - 图片：`<img>` 加载。
   - 文本：fetch 后 `<pre>` 或 markdown 渲染（`.md/.markdown` 用简单 md 渲染，其余用等宽 pre）。
   - Header：文件名 + 关闭按钮。

## 6. 边界情况

| 场景 | 处理 |
|---|---|
| 无选中会话 | 文件浏览 tab 显示空态提示 |
| 会话切换 | 重置到项目根目录 |
| 路径穿越（`../` 或绝对路径） | 后端 canonicalize + starts_with 校验 → 403 |
| 文件被删 / 不存在 | 后端 404，前端提示 |
| 大文本文件 | 预览时后端返回全文（当前 preview 无大小限制，前端先接受；若超长用滚动容器） |
| 二进制/未知类型文件 | `kind: other`，点击提示不可预览 |
| 隐藏文件/目录 | 列表跳过 |
| 目录权限不足 | 后端 500/403，前端显示错误提示 |

## 7. 影响范围

| 文件 | 改动 |
|---|---|
| `crates/visp-daemon/src/http/routes/browse.rs` | 新增 `files()` handler + `ProjectFileEntry`/`ProjectFilesResult` 类型 |
| `crates/visp-daemon/src/http/routes/preview.rs` | `mime_type()` 补 md/txt/css MIME |
| `crates/visp-daemon/src/http/routes/mod.rs` | 注册 `GET /api/sessions/{id}/files` |
| `visp-web/src/api/client.ts` + `types.ts` | `fetchProjectFiles()` + 类型 |
| `visp-web/src/components/layout/AppLayout.vue` | 侧边栏顶部 tab 切换 |
| `visp-web/src/components/sidebar/FileBrowserSidebar.vue` | **新增**文件浏览器 |
| `visp-web/src/components/chat/FilePreviewDrawer.vue` | **新增**预览抽屉 |
| `visp-web/src/utils/markdown.ts` | **重构**：markdown-it → md4x（`await init()` + `renderToHtml` + DOMPurify 消毒 + 代码高亮 highlighter） |
| `visp-web/src/components/chat/AssistantMessage.vue` | 适配新 `renderMarkdown`（异步初始化 + 消毒后 v-html） |
| `visp-web/src/components/chat/StreamingText.vue` | 适配新 `renderMarkdown`（流式 + heal 可选） |
| 测试 | 后端 files 路由单元测试；前端 FileBrowserSidebar/FilePreviewDrawer 组件测试；markdown 渲染安全测试（XSS 消毒） |

## 8. 测试策略（TDD 重点）

1. **路径安全**：files 路由的路径穿越防护（`../`、绝对路径、symlink 越界）——锁死项目目录边界。
2. **kind 分类**：扩展名 → dir/text/image/other 的映射表测试。
3. **列表规则**：隐藏文件跳过、目录在前文件在后、排序。
4. **前端 tab 切换**：两个视图互斥显示、状态保持。
5. **预览抽屉**：图片/文本/markdown 分支渲染、关闭、不支持的 kind 提示。
6. **markdown 安全**（md4x 迁移重点）：`<script>`、`<img onerror>`、`javascript:` 链接等 XSS 载荷在 DOMPurify 消毒后必须被清除；markdown 语法（表格/代码块/粗体）渲染正确。
7. **md4x 异步初始化**：`init()` 完成前渲染调用不崩溃（等待或兜底）。

## 9. 验证标准

- 后端：新增 files 路由测试全部通过；`cargo test` + `cargo clippy -D warnings` + `cargo fmt --check`。
- 前端：新增组件测试通过；`vitest run` + `vue-tsc --noEmit`。
- 手动验证（可选）：桌面版创建会话后，文件浏览可浏览项目目录、点击 md 文件在右侧抽屉预览。
