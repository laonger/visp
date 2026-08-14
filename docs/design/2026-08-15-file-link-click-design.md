# 文件链接点击跳转预览设计

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-config（prompt 约定）、visp-web（点击拦截 + 跳转链路）

## 1. 需求概述

assistant 回复中携带项目文件引用时，将其变成**可点击链接**；点击后：
1. 切换到文件浏览 tab
2. 浏览到对应目录（定位到文件所在目录）
3. 打开文件预览抽屉

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 文件链接格式 | 约定 markdown 链接 `[文件名](相对路径)`，系统提示词约定模型输出 |
| 拦截范围 | 仅项目内路径才拦截；其他链接保持 window.open 新窗口 |

## 2. 架构概览

```
LLM 回复 → markdown 渲染（md4x + DOMPurify）
  → <a href="相对路径">[src/main.js]</a>   ← 模型按约定输出相对路径
  → 用户点击
  → handleCodeCopyClick 拦截
     ├─ href 是 http/https/mailto/tel → window.open（保持现状）
     └─ href 是相对路径 → 判断是否项目内
          ├─ 项目内 → fileBrowserStore.openPath(path)
          │            ├─ 切换 AppLayout view → 'files'
          │            ├─ FileBrowserSidebar 定位到文件目录
          │            └─ FilePreviewDrawer 打开预览
          └─ 不在项目内 → 保持 window.open（兜底）
```

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-config / prompt.rs | 系统提示词新增「文件引用格式约定」：引用项目文件时用 `[文件名](相对路径)`（相对项目根），仅当文件确实存在于项目中 |
| visp-web / stores/chat.ts | 新增 `projectPath: string | null` 状态；`ensureSession` 时 `fetchSession` 缓存 project_path；切换会话时更新 |
| visp-web / stores/fileBrowser.ts | 新增 `view` 状态（'sessions' \| 'files'）+ `openPath(path, name)` action：切 tab + 定位目录 + 预览 |
| visp-web / components/layout/AppLayout.vue | `view` 状态改由 fileBrowser store 驱动（双向：tab 按钮写 store，openPath 切 tab） |
| visp-web / components/sidebar/FileBrowserSidebar.vue | 新增 `initialPath` prop 或 store 驱动：openPath 时定位到文件所在目录 |
| visp-web / utils/markdown.ts | `handleCodeCopyClick` 拦截项目内相对链接 → `fileBrowserStore.openPath`；非项目内链接保持 window.open |
| visp-web / utils/projectPath.ts | **新增**：路径规范化 + 项目内判断纯函数（相对/绝对、`..` 归一化） |

## 4. 接口与数据流

### 4.1 链接约定（prompt.rs）

系统提示词 Communication/Constraints 区新增：

```
- When referencing a file in the project, link it as `[filename](relative/path/from/project/root)`.
  Only link files that actually exist in the project. Do not link external URLs this way.
```

（具体文案实现时定，中文也可；保持现有 prompt 风格）

### 4.2 projectPath 判断逻辑（前端纯函数）

`visp-web/src/utils/projectPath.ts`：

- `normalizeRelPath(raw: string): string | null`
  - 去掉查询串/锚点（`?`/`#`）
  - 绝对路径（`/` 开头）→ 尝试 `strip_prefix(projectPath)`；命中 → 相对部分
  - 相对路径 → 逐段归一化（`.`, `..`, 空段），若 `..` 越出根 → null（不在项目内）
  - 空结果 → null
- `resolveInProject(projectPath: string, raw: string): { relPath: string } | null`
  - 返回可用的相对路径；不可用（越界/无法解析）返回 null

### 4.3 点击拦截（markdown.ts）

`handleCodeCopyClick(event)`：

```
anchor = target.closest('a')
if (!anchor) → 处理复制按钮（现状）
href = anchor.getAttribute('href')  // 用原始 href，避免 URL 解析
if 是 http/https/mailto/tel 协议 → preventDefault + window.open（现状）
else → 调用 resolveInProject(chatStore.projectPath, href)
  ├─ 命中 → preventDefault + fileBrowserStore.openPath(relPath, 文件名)
  └─ 未命中 → 不 preventDefault（浏览器默认行为 / 或 window.open）
```

> 注意：md4x 渲染后 `<a href>` 是相对路径字符串。用 `getAttribute('href')` 取原始值（`anchor.href` 会被浏览器解析成绝对 URL）。`openLinksInNewTab` 已给所有 `<a>` 加 `target=_blank`——**项目内链接不应 target=_blank**，需在 openPath 拦截时 preventDefault 即可（不冲突）。

### 4.4 跳转链路（fileBrowser store）

```ts
// fileBrowser.ts
state: {
  previewFile: ProjectFileEntry | null,
  view: 'sessions' | 'files',   // 从 AppLayout 提升到这里
  pendingDir: string | null,    // FileBrowserSidebar 定位目标
}
actions: {
  switchView(v) { this.view = v }
  openPath(relPath: string, name: string) {
    // relPath 可能是文件路径（含文件名），定位到其所在目录
    const dir = relPath.split('/').slice(0, -1).join('/')
    this.pendingDir = dir
    this.view = 'files'
    this.previewFile = { name, path: relPath, kind: inferKind(name) }
  }
}
```

### 4.5 FileBrowserSidebar 定位

- 新增 prop `pendingDir: string | null` + watch：pendingDir 变化时 `loadDir(pendingDir)` 并清空
- 或 store 驱动：FileBrowserSidebar 直接读 `fileBrowserStore.pendingDir`，watch 后加载对应目录并清空

## 5. 边界情况

| 场景 | 处理 |
|---|---|
| 链接是外部 URL（http/https） | 保持 window.open 新窗口 |
| 相对路径含 `..` 越出项目根 | resolveInProject 返回 null → 不拦截 |
| 链接文件不存在 | 前端不校验存在性（打开预览时 FilePreviewDrawer fetch 404 显示错误）；不在拦截前额外请求 |
| 绝对路径在项目内 | strip_prefix(projectPath) 命中 → 拦截 |
| 无选中会话（projectPath 为 null） | 不拦截（保持现状） |
| 链接带 `?query`/`#anchor` | 剥离后再判断 |
| 文件名与链接文本不一致 | 以 href 路径为准（preview 用 href），文本仅作显示 |
| markdown 渲染的 target=_blank | 项目内链接点击被 preventDefault，不触发新窗口 |

## 6. 影响范围

| 文件 | 改动 |
|---|---|
| `crates/visp-config/src/prompt.rs` | 系统提示词新增文件链接约定 |
| `visp-web/src/stores/chat.ts` | `projectPath` 状态 + ensureSession 时缓存 |
| `visp-web/src/stores/fileBrowser.ts` | `view`/`pendingDir` 状态 + `openPath`/`switchView` action |
| `visp-web/src/utils/projectPath.ts` | **新增**路径规范化/项目内判断纯函数 |
| `visp-web/src/utils/markdown.ts` | `handleCodeCopyClick` 拦截项目内链接 |
| `visp-web/src/components/layout/AppLayout.vue` | tab 状态改由 store 驱动 |
| `visp-web/src/components/sidebar/FileBrowserSidebar.vue` | 支持 pendingDir 定位 |
| 测试 | projectPath 纯函数测试；markdown 点击拦截测试；AppLayout tab 驱动测试；FileBrowserSidebar 定位测试 |

## 7. 测试策略（TDD 重点）

1. **projectPath 纯函数**：相对路径、绝对路径（在/不在项目内）、`..` 越界、query/anchor 剥离、空路径。
2. **点击拦截**：项目内相对链接 → openPath（不发 window.open）；外部 URL → window.open；越界路径 → 不拦截。
3. **跳转链路**：openPath 后 view='files' + pendingDir 正确 + previewFile 打开。
4. **FileBrowserSidebar 定位**：pendingDir 变化加载对应目录。
5. **prompt 约定**：默认提示词含文件链接约定（现有 prompt 测试风格）。

## 8. 验证标准

- 后端：`cargo test`（prompt 测试）+ `cargo clippy -D warnings` + `cargo fmt --check`。
- 前端：新增测试通过；`vitest run` 无回归；`vue-tsc --noEmit` 0 错误。
- 手动验证（可选）：让模型在回复中引用文件，点击链接观察跳转。
