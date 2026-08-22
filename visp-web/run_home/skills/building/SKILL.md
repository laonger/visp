---
name: building
description: 游戏构建与打包工作流。Use when all modules are coded and ready to build the deliverable index.html, after modifying js files and needing a rebuild, when build fails, or when the built page is black-screen. Triggers include "构建", "打包", "重新构建", "交付", "run_esbuild", "esbuild", "黑屏", "file://". Covers build steps, post-build checklist (boot exposure, canvas id), and black-screen defense. Cross-cutting rules (sub-agent bans, verification bans) live in AGENTS.md.
---

# 游戏构建工作流

## 适用场景

- 所有模块编码完成，需要产出可交付的 `index.html`
- 修改 `js/**/*.js` 后需要重新构建
- 构建报错，或构建后页面黑屏需要排查

**前置条件**：各模块编码已完成，`js/main.js` 可作为入口 import 全部游戏模块。

## 工作流

```
构建前检查（源码约束） -> 执行构建 -> 构建后检查清单 -> 交付验收
```

## 构建前检查（源码约束，违反则构建报错退出）

1. **真正的 ES module**：`js/main.js` 必须 `import` 所有游戏模块（如 `import { createUI } from './ui.js'`），各模块用 `export` 导出。esbuild 只打包从入口 `import` 可达的模块。
2. **入口约定**：游戏入口为 `js/main.js` 导出 `boot()`；构建后模板自动追加 `boot()` 调用。
3. **无循环依赖**：模块依赖不得成环（esbuild 会报错）。
4. **不得依赖"合并后同作用域"的全局变量通信**--那是旧方案的假设，esbuild 打包不保证作用域合并。

## 执行构建

通过 **`run_esbuild` 工具**调用 esbuild 独立二进制（不依赖 Node.js）：

- 参数：`entry`（如 `js/main.js`）、`outfile`（如 `index.html`）、可选 `title`、`minify`。
- 工具内部执行 `esbuild <entry> --bundle --format=iife --tree-shaking=false`，剥离 import/export 生成自包含 JS，注入 HTML 模板（CSS、诊断条、错误捕获、`boot()` 调用），写入 `outfile`。
- 产物：单个自包含 `index.html`（内联 CSS + 内联 JS，含诊断条与错误捕获）。

⚠️ **修改 `js/**/*.js` 后必须重跑构建**才能同步到 `index.html`--"编辑后忘记构建"是此方案典型坑。

## 模板 DOM 契约（构建产物固定提供，代码必须遵守）

`run_esbuild` 生成的 HTML 模板提供以下固定 DOM 契约，游戏代码的元素引用**必须**与此一致：

| 契约项 | 游戏页（index.html） | 测试页（test/test.html） |
|---|---|---|
| 主 canvas | `<canvas id="game">` | `<canvas id="game">` |
| 诊断条 | `<div id="diag">`（含 `<span id="diag_proto">`） | 同左 |
| 结果面板 | - | `<pre id="results">` |
| 就绪回调 | `window.__gameReady()`（boot 成功后调用，隐藏诊断条） | 同左 |
| 入口调用 | 模板末尾自动调用 `boot()` | 模板末尾自动调用 `run()` |

**强制规则**：
- 获取主 canvas 一律 `document.getElementById('game')`--禁止使用其他 id（如 `gameCanvas`、`game-canvas`，历史上均导致 null TypeError 黑屏）。
- 开发期手写的 index.html（如有的话）同样统一 `id="game"`，与构建模板保持一致。
- 其他 UI 元素（HUD、按钮等）由游戏 JS 动态创建时，创建处与引用处必须使用相同 id 字符串。
- 构建工具会自动校验产物中的悬空 id 引用并输出 `⚠ DOM 契约警告`--**出现警告必须修正后重建**，不得带警告交付。

## 精致绘制配方（渲染实现的品质底线）

美术规格由设计文档定义（见 `technical-design` 技能），以下是 Canvas 绘制的**品质底线配方**--渲染模块（renderer）实现任何游戏元素时必须达到此标准，禁止纯色扁平几何图形：

1. **元素主体**：径向渐变填充（中心亮色 -> 边缘深色，同一色相明暗两级），而非单色 `fillStyle`。
2. **高光**：左上方一个半透明白色椭圆高光（模拟光源），配 1-2 个小圆形镜面反射点。
3. **边缘处理**：细描边（深色，比主体边缘色更深）+ 底部轻微环境反光。
4. **状态强调**：选中/悬停元素加外发光（`shadowBlur` + shadowColor）或放大呼吸动画。
5. **背景**：纵向渐变底色（顶部略亮）+ 少量静态装饰（星星/噪点，构造时随机一次）+ 主场景区域轻微暗角或半透明底板。
6. **特效**：消除/命中用粒子迸裂（渐隐小圆点，颜色取自元素主色），得分用上浮渐隐飘字。
7. **emoji 备选**：低复杂度场景允许直接用 emoji 字形渲染元素（如 `💎🔴🟠🟢❤️⭐🔷`，`ctx.fillText` 绘制，字号=格宽的 ~0.8）--emoji 自带渐变与光泽，效果远超手绘几何图形，是快速达到精致观感的捷径。

**动画曲线建议（手感实现参考，不进验收）**：加减速曲线（ease-in/out）是手感主观部分，设计文档的动画规格只验收时长/同步/迁移三要素；曲线实现可参考：下落/位移用 ease-in（加速），弹出/出现用 ease-out（减速），交换用 ease-in-out。

## 构建后检查清单（强制，黑屏高发点）

构建完成后、交付验证前，**逐项确认**：

1. **boot 全局暴露**：esbuild 打包为 IIFE 后 `boot` 不在外部作用域，模板在 IIFE 外部调用 `boot()` 会报 `boot is not defined` 导致黑屏。必须在 `js/main.js` 末尾写 `window.boot = boot;`。
2. **boot 逻辑完整**：`boot()` 内部必须完成 canvas 获取（`getElementById('game')`）与游戏装配（创建游戏实例、绑定输入、启动主循环），并调用 `window.__gameReady()` 隐藏诊断条。boot 逻辑缺失/错误同样导致白屏（历史案例：f28 白屏根因即 boot 内部未正确装配）。
3. **canvas id 一致**：代码中 `getElementById(...)` 引用的 id 必须与构建模板 HTML 中的 canvas id 完全一致（历史案例：`gameCanvas` vs `game`、`game-canvas` vs `game`，均导致黑屏）。
4. **确认已重新构建**：如果刚修改过 `js/**/*.js`，确认产物包含最新代码。
5. **测试页入口暴露（构建 test.html 时）**：测试页模板末尾自动调用 `run()`，esbuild 打包为 IIFE 后 `run` 不在外部作用域——必须在测试入口文件（如 `test/test.js`）末尾写 `window.run = run;`，否则报 `ReferenceError: Can't find variable: run` 导致测试页 JS 崩溃、结果永不回传（历史案例：f34 测试页 5 次超时的根因）。

## 交付验收

发布前必须用浏览器以 **`file://` 协议直接打开构建产物 `index.html`**，确认游戏可玩（无黑屏、可交互）。**不得跳过、不得用 http 预览替代**。可玩性确认流程见 `testing` 技能。

## 根因：为什么必须内联打包

浏览器以 `file://` 直接打开 `index.html` 时，**外部** module 脚本（`<script type="module" src="...">`）会被 Chromium 的 CORS 策略**静默拦截且不触发 error 事件** -> 黑屏。

构建期把所有 ES module 合并为**单个内联 `<script type="module">`**（无 `src`）嵌进 `index.html`。内联 module 无外部 fetch，浏览器不做来源检查，天然免疫 CORS 与 MIME 问题--这是「file:// 双击即玩」的根基。

## 黑屏防御（构建模板已内置）

- `#diag` 诊断条：HTML 阶段即生效，显示当前协议，游戏启动成功后自动隐藏--黑屏时能看到错误文本而非纯黑。
- `window.onerror` 捕获（含脚本加载失败分支）写入诊断条。
- 开发期若黑屏：**先调用 `get_browser_errors` 获取页面真实 JS 错误**（含 stack，独立上报不依赖页面存活）-> 再核对「构建后检查清单」-> 确认是否忘记构建。**禁止用 vision 猜测黑屏原因**（对空白/纯色小图误判率高，浪费轮次）。

## 构建与测试的关系

- 测试页 `test/test.html` 由 `run_esbuild`（`test: true`）打包为**内联 IIFE**（与游戏页同机制），需经 http preview 端点打开的原因是测试结果桥（TEST_BRIDGE 注入与回传）依赖 daemon 的 preview 路由，而非 CORS。
- 测试永远针对**源码 modules**；游戏构建产物 `index.html` 不做测试入口。
- 构建只在发布/交付前执行；开发迭代验证走测试页或 preview。