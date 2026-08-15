# 发布功能增强设计（AI 游戏名 + 截图封面）

> 日期：2026-08-15
> 状态：待用户审核
> 范围：visp-web（发布弹窗/抽屉）、visp-daemon（preview 注入截图桥）

## 1. 需求概述

增强游戏发布体验：

1. **游戏名称由 AI 预填**：发布弹窗打开时，自动从设计文档等来源推断游戏名（替代纯项目目录名）。
2. **封面使用预览抽屉 iframe 的截图**：daemon 注入截图桥，游戏 canvas 响应截图请求返回截图作为封面；截图失败时回退手动选择封面。

**已确认的决策**（用户选定）：

| 决策点 | 方案 |
|---|---|
| 游戏名来源 | 设计文档优先：`docs/design/` 文件名 → TODO.md 标题 → 用户需求提炼 → 项目目录名 |
| 截图实现 | daemon 注入截图桥（preview 返回 HTML 时注入脚本，游戏 canvas 响应 postMessage 截图）；失败回退手动选封面 |

## 2. 架构概览

### 2.1 游戏名推断

```
打开发布弹窗
  → fetchProjectFiles(sessionId, 'docs/design')   读设计文档列表
  → 提取最新设计文档文件名 <topic> → 游戏名候选
  → 无 design 目录 → fetchProjectFiles 读 TODO.md 首行标题（# <名>）
  → 无 → 从 last_user_message 提炼（去掉"做一个/实现/游戏"等词）
  → 无 → project_path basename（现状兜底）
  → 填入 PublishGameModal.defaultName
```

### 2.2 封面截图

```
preview_file 返回 text/html → 注入截图桥脚本（<script> 前置）
  游戏页面内：脚本监听 window 'message' 事件
    收到 {type: 'visp-capture'} →
      - 优先找最大 <canvas> 元素 → toDataURL()
      - 无 canvas → 用 CanvasRenderingContext2D 绘制 body 快照（简化版）
      - postMessage 回父窗口 {type: 'visp-capture-result', dataUrl, error?}

发布弹窗/抽屉：
  点发布 → iframeRef.contentWindow.postMessage({type:'visp-capture'}, '*')
  → 父窗口监听 'message' 收 dataUrl
  → 转 Blob File → 作为 publishGame 的 cover 字段（multipart）
  → 截图失败/超时 → 回退手动选封面（现状）
```

## 3. 模块职责

| 模块 | 职责 |
|---|---|
| visp-daemon / preview.rs | `preview_file` 对 text/html 响应注入截图桥脚本（小段原生 JS，无新依赖） |
| visp-web / GamePreviewDrawer.vue | openPublish 时先推断游戏名（fetchProjectFiles 读 design/TODO）+ 触发 iframe 截图 |
| visp-web / utils/gameName.ts | **新增**：游戏名推断纯函数（设计文档名/TODO 标题/需求提炼/兜底） |
| visp-web / utils/captureFrame.ts | **新增**：截图桥封装（postMessage 请求 + 监听结果 + 超时/失败处理） |
| visp-web / PublishGameModal.vue | 接收 AI 推断的游戏名 + 截图 cover（失败回退手动） |

## 4. 接口与数据流

### 4.1 截图桥协议

- 父 → iframe：`postMessage({ type: 'visp-capture' }, '*')`
- iframe → 父：`postMessage({ type: 'visp-capture-result', dataUrl?: string, error?: string }, '*')`

注入脚本（preview.rs 在 HTML 前插入，约 30 行原生 JS）：
```js
// 优先 canvas：游戏通常用 canvas 渲染，最可靠
window.addEventListener('message', (e) => {
  if (e.data?.type !== 'visp-capture') return
  const result = { type: 'visp-capture-result' }
  try {
    const canvases = [...document.querySelectorAll('canvas')]
    const canvas = canvases.sort((a,b) => b.width*b.height - a.width*a.height)[0]
    if (canvas) {
      result.dataUrl = canvas.toDataURL('image/png')
    } else {
      // 无 canvas：绘制 body 到离屏 canvas
      ...（简化 DOM 快照）
    }
  } catch (err) {
    result.error = String(err)  // 跨域纹理等 → 父端回退手动选
  }
  e.source?.postMessage(result, '*')
})
```

### 4.2 游戏名推断（utils/gameName.ts）

```ts
// 从设计文档文件名提取 topic：'2026-08-15-pong-design.md' → 'pong'
export function extractTopicFromDesignFilename(name: string): string | null
// 从 markdown 首行标题提取：'# Pong 游戏' → 'Pong 游戏'
export function extractTitleFromMarkdown(text: string): string | null
// 从用户需求提炼：'帮我做一个打砖块游戏' → '打砖块游戏'
export function refineGameNameFromPrompt(prompt: string): string
// 主函数：按优先级返回游戏名
export async function inferGameName(sessionId, projectPath, lastUserMessage): Promise<string>
```

优先级：design 文件名 → TODO 标题 → 需求提炼 → basename。

### 4.3 发布流程改动

GamePreviewDrawer.openPublish：
```
const name = await inferGameName(...)
defaultGameName = name
// 触发截图（异步，不阻塞弹窗打开）
captureFrame(iframeRef) → 成功后存 coverRef
publishOpen = true
```
PublishGameModal：
- `defaultName` = AI 推断名
- cover 来源：截图 dataURL（转 Blob File）优先；无则用户手动选

## 5. 边界情况

| 场景 | 处理 |
|---|---|
| 无 docs/design 目录 | 跳 TODO.md → 需求提炼 → basename |
| 设计文档名无意义（如 2026-08-15-design.md） | extractTopic 失败 → 下一级来源 |
| 游戏无 canvas（纯 DOM 游戏） | 注入脚本 DOM 快照兜底 |
| canvas 含跨域纹理 | toDataURL 抛错 → error → 父端回退手动选 |
| 截图超时（游戏阻塞/无响应） | captureFrame 超时（如 2s）→ 回退手动选 |
| iframe 跨域（Tauri） | postMessage 跨域可用（不用 contentDocument），截图桥协议兼容 |
| agent 无设计文档且无需求（新会话） | 回退 project_path basename（现状） |

## 6. 影响范围

| 文件 | 改动 |
|---|---|
| `crates/visp-daemon/src/http/routes/preview.rs` | text/html 注入截图桥脚本 |
| `visp-web/src/utils/gameName.ts` | **新增**游戏名推断纯函数 |
| `visp-web/src/utils/captureFrame.ts` | **新增**截图桥封装 |
| `visp-web/src/components/chat/GamePreviewDrawer.vue` | openPublish 推断游戏名 + 触发截图 |
| `visp-web/src/components/chat/PublishGameModal.vue` | 接收 AI 名 + 截图 cover（回退手动） |
| 测试 | gameName/captureFrame 单测；drawer/modal 测试更新；preview.rs 注入测试 |

## 7. 测试策略（TDD 重点）

1. **gameName 推断**：设计文档名提取、TODO 标题提取、需求提炼、优先级、兜底。
2. **captureFrame**：postMessage 发送、结果监听、超时、错误回退。
3. **preview.rs 注入**：text/html 响应含截图桥脚本；非 html 不注入。
4. **drawer/modal**：defaultName 为 AI 名（更新现有 basename 断言）；cover 用截图（更新现有断言）。

## 8. 验证标准

- 前端：新增测试通过；`vitest run` 无回归；`vue-tsc --noEmit` 0 错误。
- 后端：`cargo test` + `cargo clippy -D warnings` + `cargo fmt --check`。
- 手动验证（可选）：桌面版打开发布弹窗，游戏名自动填充，封面为游戏画面截图。
