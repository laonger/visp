# TODO tab 功能设计

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-web（前端侧边栏 + store）

## 1. 需求概述

侧边栏新增第三个 tab「TODO」，显示当前会话项目的 TODO 文档：

1. 侧边栏顶部 tab 从两个（会话列表 | 文件浏览）扩展为三个（会话列表 | 文件浏览 | TODO）
2. TODO tab 显示当前会话项目内的 `TODO.md`（markdown 渲染）
3. **创建会话成功后默认切换到 TODO tab**

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| TODO 文件位置 | 项目内查找 `TODO.md`（preview 端点，相对路径），找不到显示提示 |
| TODO 展示方式 | md4x markdown 渲染（复用现有 renderMarkdown） |

## 2. 架构概览

```
┌─────────────────────────────────────────────┐
│  AppLayout.vue 侧边栏                       │
│  ┌───────────────────────────────────────┐  │
│  │ Tab: [会话列表] [文件浏览] [TODO]      │  │
│  ├───────────────────────────────────────┤  │
│  │ SessionSidebar (v-show)              │  │
│  │ FileBrowserSidebar (v-show)          │  │
│  │ TodoSidebar (v-show) ← 新增          │  │
│  └───────────────────────────────────────┘  │
└─────────────────────────────────────────────┘

TodoSidebar:
  props.sessionId → 尝试读取项目内 TODO.md
    GET /api/sessions/{id}/preview/TODO.md       （根目录）
    GET /api/sessions/{id}/preview/docs/todo/TODO.md  （常见路径）
    命中 → renderMarkdown 渲染
    未命中（404）→ 显示"项目内未找到 TODO.md"提示

创建会话流程:
  SessionSidebar 创建成功 → router.push
    + fileBrowserStore.switchView('todo')   ← 新增：默认切到 TODO tab
```

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-web / stores/fileBrowser.ts | `view` 类型扩展为 `'sessions' \| 'files' \| 'todo'`；`switchView` 参数同步扩展；新增 `setView`/默认逻辑 |
| visp-web / AppLayout.vue | 新增第三个 tab 按钮（class `tab-todo`），`v-show` 挂载 TodoSidebar |
| visp-web / TodoSidebar.vue | **新增**：props `sessionId`；watch sessionId → 依次尝试读取 TODO.md 路径 → markdown 渲染；无会话/未找到时显示空态 |
| visp-web / api/client.ts | 复用 `request` 或直接 fetch preview URL（FilePreviewDrawer 模式） |

## 4. 接口与数据流

### 4.1 TODO.md 读取

复用现有 preview 端点 `GET /api/sessions/{id}/preview/{*path}`（canonicalize 防穿越，md → text/markdown）。

前端尝试的路径顺序（相对项目根）：
1. `TODO.md`
2. `docs/todo/TODO.md`
3. `docs/TODO.md`

任一返回 200 → 用 `renderMarkdown(content)` 渲染；全部 404 → 显示"项目内未找到 TODO.md"提示。

> 说明：TODO 文件是 AI 助手生成的（AGENTS.md 已要求"制作 TODO.md 作为总计划纲领"），约定放在项目根 `TODO.md` 或 `docs/todo/TODO.md`。多路径尝试是为了兼容常见放置习惯。

### 4.2 view 状态扩展

```ts
// fileBrowser.ts
state: { view: 'sessions' as 'sessions' | 'files' | 'todo', ... }
switchView(v: 'sessions' | 'files' | 'todo') { this.view = v }
```

创建会话后默认切到 TODO：SessionSidebar 的 `handleSelectPath` onSuccess 回调里加 `fileBrowserStore.switchView('todo')`。

## 5. 边界情况

| 场景 | 处理 |
|---|---|
| 无选中会话 | 显示"请先选择一个会话"空态（与 FileBrowserSidebar 一致） |
| 项目内无 TODO.md | 依次尝试多路径后仍 404 → 显示"未找到 TODO.md"提示 |
| TODO.md 加载失败（网络/非 200） | 显示错误提示 |
| 会话切换 | watch sessionId → 重新加载新项目 TODO |
| TODO.md 较大 | markdown 渲染 + 侧边栏滚动容器（与 markdown-body 样式一致） |
| TODO.md 含 checkbox 列表 | markdown 渲染展示（只读，不可交互——用户已确认） |

## 6. 影响范围

| 文件 | 改动 |
|---|---|
| `visp-web/src/stores/fileBrowser.ts` | `view` 类型扩展为三态 |
| `visp-web/src/components/layout/AppLayout.vue` | 第三个 tab 按钮 + TodoSidebar 挂载 |
| `visp-web/src/components/sidebar/TodoSidebar.vue` | **新增**（TODO 读取 + markdown 渲染） |
| `visp-web/src/components/sidebar/SessionSidebar.vue` | 创建会话成功回调里 `switchView('todo')` |
| 测试 | fileBrowser store 三态测试；AppLayout tab 测试；TodoSidebar 组件测试 |

## 7. 测试策略（TDD 重点）

1. **store 三态**：`switchView('todo')` 后 view 更新；初始仍为 'sessions'。
2. **AppLayout tab**：三个 tab 互斥显示；点击 `tab-todo` 切到 TODO。
3. **TodoSidebar**：有会话+有 TODO → 渲染 markdown（含 h1/列表）；404 → 提示；无会话 → 空态；会话切换重新加载。
4. **创建会话后默认 TODO**：handleSelectPath onSuccess → view 变 'todo'。

## 8. 验证标准

- 前端：新增测试通过；`vitest run` 无回归；`vue-tsc --noEmit` 0 错误。
- 手动验证（可选）：桌面版创建/选择会话后，TODO tab 显示项目 TODO 文档。
