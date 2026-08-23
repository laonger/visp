---
name: testing
description: 游戏测试与验证工作流。Use when verifying game playability before delivery, taking screenshots to confirm rendering, investigating black-screen or visual issues reported by the user, or running integration tests and reading test results. Triggers include "测试", "验证", "验收", "黑屏", "截图", "vision", "get_test_results", "集成测试", "test.html". Covers the delivery verification flow (vision + real interaction), integration test protocol, and test page rules. Cross-cutting rules (sub-agent bans, verification bans) live in AGENTS.md.
---

# 游戏测试与验证工作流

## 适用场景

- 交付前验证游戏可玩（主流程，每个项目必走）
- 用户反馈黑屏/显示异常/交互失灵时排查验证
- 测试场景清单非空时运行集成测试（见「集成测试流程」）

**前置条件**：构建已完成（`index.html` 已产出，见 `building` 技能）。

## 验证职责分离

- **子 agent（fixer 等）**：只负责实现代码，不做业务逻辑验证（可做语法级静态检查，与 AGENTS.md「子 agent 禁令」一致）。写完即完成。
- **主 agent**：承担全部验证。浏览器验证涉及 visp-desktop 预览抽屉/UI 操作，子 agent 无此能力--**不得**把验证步骤放入 fixer 任务。

## 交付验证流程（主流程，强制）

每个项目交付前，主 agent 必须按序执行：

1. **打开预览**：`open_game_preview` 打开 `index.html`，等待页面加载（约 3-5s）。
2. **截图**：`capture_game_preview` 截取当前画面（返回文本含截图路径与 `<image: path>` 标记）。
3. **视觉确认**：用 **`vision` 工具**查看截图。**调用时 prompt 中必须附带 `<image: 截图路径>` 标记**（复制上一步返回中的标记即可）--不带标记则 vision 子代理看不到图，验证无效。检查三类问题：
   - **结构正确性**：棋盘/场景渲染正常（非黑屏）、UI 文字正确、元素位置正确、整体布局符合设计。
   - **渲染残留**：是否有**重影/半透明叠加层/上次帧残留/元素重叠/裁剪/调试标记**（如 CANVAS-MARK）——此类问题由渲染不变式（Wave 0 测试组 R1-R4）优先拦截，vision 仅辅助确认；若 vision 疑似发现残留，先跑测试页的渲染测试组确认，而非反复截图猜测。
   - **美术品质**：配色是否协调（对比度足够、颜色不脏）、宝石/元素是否精致可辨（有渐变/高光/光泽感，而非纯色扁平图形）、UI 是否有品质感（面板/字体处理）。
   - **确认上限（强制）**：对**同一画面状态**（如"菜单/棋盘/空白"），vision 确认**最多 2 次**；2 次仍不确定时，**停止反复截图**，改用确定性手段判断：`get_browser_errors`（页面 JS 错误）、测试页测试结果、构建产物检查——f42 教训：连续 6 次 vision 确认同一画面状态（菜单/棋盘/空白）浪费 3 分钟且无结论。
4. **审美迭代（上限 2 轮）**：若美术品质不达标（纯色扁平、配色脏、元素难辨认），让 vision 输出**具体改进点**（如"宝石为纯色圆形，缺高光与渐变"、"背景与棋盘对比度不足"），主 agent 按改进点修改渲染代码（参照 `building` 技能的精致绘制配方与设计文档美术规格），重建后重新截图验证。**最多迭代 2 轮**，达标或用尽轮次即进入下一步，防止无限打磨。
5. **可玩性结论**：综合截图确认结果，给出"可玩/不可玩"结论；不可玩则回到修复流程，**修复后必须重新构建并重新验证**。**渲染 bug（重影/残留/错位等）修复后，必须用"修复前/修复后截图对比"确认**——不要凭猜测宣布修复（f38 教训：修 5 轮仍"依然有 bug"）。
6. **交付声明**：只有本流程全部通过后才可声称"已验收/已交付"。

**无效验证禁令**（历史教训，违反即视为未验证）：

- ❌ 禁止 python 像素采样分析 PNG 颜色统计（无法证明画面真实渲染）
- ❌ 禁止 `read_file` 读取图片文件（工具会直接报错拒绝；模型无法从二进制图片判断画面）
- ✅ 图片的唯一有效验证方式是 `vision` 工具

**黑屏排查顺序**：先调用 `get_browser_errors` 获取页面真实 JS 错误（含 stack，错误桥独立上报，页面崩溃也不丢）-> 再核对 `building` 技能的构建后检查清单（boot 暴露/canvas id/忘记构建）-> 修复后重建并重新走本流程。**禁止**用 vision 猜测黑屏原因（vision 对空白小图误判率高）。

## 集成测试流程（设计内容驱动，非空即跑）

**启用策略**：work-plan「测试基础设施」生成的测试清单（来自设计文档的「规则不变式」+「交互声明」）**非空即必跑**--含动画/交互声明的项目天然非空；纯静态项目清单自然为空。启用与否在用户审批计划时可见。

**测试场景来源**：设计文档「规则不变式」每条映射一个时序/状态断言测试；「交互声明」每个操作映射一个交互测试。测试场景清单由 work-plan 规划时生成。

### 时序测试（同步步进，禁止真实等待）

- 直接 import 被测模块（引擎/状态机），**同步调用 `update(dt)` 步进**（如 600 帧循环），在多个时刻断言「规则不变式」的每一条。
- **测试代码内禁止用真实等待推进游戏时间或等待断言成立**（`setTimeout`/`sleep` 等）--同步步进 `update(dt)` 模拟时间流逝，<1s 完成，不依赖真实时间，这是测试"快"的根基。上报兜底定时器（见「测试结果上报协议」）不在此列。
- 断言动画在声明时长内完成状态迁移（卡顿/死循环检测）：步进超过时长上限后，状态必须离开过渡态。
- 随机路径用种子 rng（可测性契约），断言确定性。

### 交互测试（合成事件）

- 对「交互声明」的每个操作合成事件：键盘用 `dispatchEvent(new KeyboardEvent('keydown', {key}))`；指针用 `dispatchEvent(new PointerEvent('pointerdown', {clientX, clientY, pointerId}))`--**必须带完整 clientX/Y/pointerId**（offsetX 在合成事件下不可靠）。
- 断言操作后的预期状态变化（如点击相邻元素后交换发生）。
- **交互声明全部操作必测（强制）**：开始/点击/交换/重新开始/暂停等每个声明操作都要有对应交互测试——**鼠标点击/键盘操作类 bug（如 f42"鼠标不能点击"）必须在测试阶段拦截**，不得漏到用户；交互测试失败即修复，受「失败裁决规则」与「修复迭代上限」约束。
- 合成事件测试定位为**覆盖面**；主 agent 的真实交互（交付验证流程第 4 条）定位为**抽检**，两者互补。

### 失败裁决规则（强制）

测试失败时，**先回读设计意图**，判断是不变式错还是代码错：

- 不变式本身与设计意图不符 -> 修正设计文档与不变式（须经用户知晓）
- 代码违反不变式 -> 修复代码
- **禁止为让测试通过而弱化断言**（如把精确断言改成恒真、放宽到无意义）--这是自愈式腐蚀，会让整个机制失效。

### 修复迭代上限（强制）

测试失败修复**上限 2 轮**；用尽后降级为"已知问题清单"交用户决策，不得无限循环。

### 测试页构建与结果获取

**执行顺序（强制，f47 教训）**：必须严格按 **① 构建 test.html → ② open 测试页 → ③ get_test_results** 执行——**不得**在构建/open 之前调用 get_test_results（工具等 20s 也白等，f47 实测 12 次全 "No test results" 因主 agent 先查后 open/查旧构建）；**不得**open 旧版 test.html（改 test.js 后必须先重建再 open）；重建后**必须立即 open + get_test_results 验证**，不得搁置去干别的。

1. **测试页构建**：用 `run_esbuild` 工具（`test: true`）构建 `test/test.html`：`entry` 为测试入口（如 `test/test.js`，import 所有被测模块 + runner），`outfile` 为 `test/test.html`，`test: true` 生成测试页模板（`#results` 面板、`run()` 入口）。**构建前确认测试入口已暴露 `window.run = run`**（模板末尾自动调用 `run()`，IIFE 打包后 `run` 不在全局作用域会报 `ReferenceError: Can't find variable: run` 崩溃）。
2. **打开测试页**：在 visp-desktop 预览抽屉中打开 `test/test.html`（preview 端点）--测试与游戏在同一浏览器引擎环境中运行，行为一致；不依赖独立浏览器。
3. **获取结果（自动等待）**：打开测试页后**直接调用 `get_test_results`**——该工具**内部自动轮询等待最多 20s**（runner 2s 上报 + TEST_BRIDGE 10s 兜底），**无需手动 sleep**、无需反复重试。期间**不得切换预览页面**（切换会重建 iframe，清除 TEST_BRIDGE 的兜底定时器，导致结果永不回传）。
4. **禁止用 vision 判断测试页**：测试页截图是 **300x150 黑色 canvas 属正常**（测试页不渲染游戏画面，canvas 无尺寸设置时默认 300x150）--**不得**用 vision 截图判断测试页是否加载/测试是否通过，也不得用像素采样分析测试页截图；测试页状态**只能用 `get_test_results` 判断**。
5. **无结果处理（强制）**：若 `get_test_results` 等待满 20s 仍返回 "No test results available"（工具会自动附带已捕获的浏览器 JS 错误，若无错误可再调 `get_browser_errors` 确认），**如实报告测试失败**（TODO 标记 `[~] 测试未跑通（原因）`），**禁止**：反复重试、创建替代测试页（如 minimal.html）、改用其他文件名绕道、将未跑通的测试标 `[x]`。
6. **失败处理**：测试**跑通但**有失败用例时，按「失败裁决规则」定性后修复，重建测试页并重新获取结果，受「修复迭代上限」约束。

### 测试结果上报协议（测试页必须遵守）

`get_test_results` 工具不读取任何猜测的全局变量。正确协议：

- daemon 的 preview 路由在 `test/*.html` 中注入 `TEST_BRIDGE_SCRIPT`，定义 `window.__vispReportTestResults({passed, failed, details})`。
- 测试页**必须调用** `window.__vispReportTestResults({ passed, failed, details })` 上报结果（passed 通过数 / failed 失败数 / details 失败详情数组，可选）。
- 若测试页 10 秒内未上报，注入桥自动 POST `{timeout: true}`，`get_test_results` 显示 `WARNING: Test timed out`。
- **必须**：测试脚本在 IIFE 顶部设置 2s 兜底定时器调用上报函数，即使测试中途异常退出也能回传已收集结果（幂等：重复调用只上报一次）。

## 验证边界（诚实声明）

机器验证（集成测试 + vision 截图）覆盖：**结构正确性、时序/动画正确性、交互响应、美术品质**。

**不覆盖**：手感（速度/曲线的主观感受）、平衡性、趣味性。这些由设计阶段的响应预算（动画规格）+ vision 审美评估 + 用户试玩覆盖。

**"测试全绿但用户不满"的迭代路径**：用户反馈手感问题时，正解是**回去调设计预算（动画规格的时长/响应预算）再改代码**，而不是盲目加断言或弱化断言。

## 测试编写规范

### 不做开发期伴随测试

开发过程中**不写伴随式测试**：`js/` 源码目录下不出现 `.test.js` 文件，fixer 任务不含任何测试编写。所有测试在实现完成后由主 agent 在 `test/` 目录统一编写。

### 只做集成测试

所有实现完成后，在 `test/` 目录下写集成测试，验证多模块协作后的整体功能与**逻辑正确性**。**粒度按验证需要定**：可 import 单个模块做同步步进断言（时序测试），也可组合多模块验证协作（交互测试）--不做的是"开发期伴随测试"，不是"模块级断言"。**测试必须覆盖设计文档「规则不变式」的全部条目与以下场景，缺一不可**：

> **测试前置**：`test/test.js` 在 **Wave 0** 由主 agent 基于设计文档契约生成（work-plan 第 4 步），作为"测试即契约"——fixer 实现时以 test.js 的对应测试组为验收参照；Wave N+2 才构建 test.html 并执行（此时模块已齐全）。

- **逻辑正确性与边界**：核心逻辑函数在边界输入下不崩溃且结果正确（空棋盘、越界索引、数组边界、无解状态、空输入）；**任何索引/数组访问在边界上不得抛 TypeError/undefined 错误**（如棋盘 `grid[r][c±1]` 越界）。棋盘/数据结构必须满足设计文档「规则不变式」（如"每格恰一个元素"、"同列元素保持相对顺序"）。
- **文字显示**：UI 文字（标题、分数、提示、操作说明等）正确显示，无乱码、无缺失、无溢出。
- **元素位置**：UI 元素（按钮、面板、HUD 等）位置正确，无重叠、无错位、无超出画面。
- **操作响应**：按键/鼠标/触控操作正常响应，游戏逻辑按预期工作。
- **状态机迁移**：每个动画/过渡状态在声明时长内离开（防卡死），状态机不进入未定义状态。

### 测试运行器

项目自带 `test/runner.js`（零依赖原生 runner，提供 `test`/`describe`/`assert` 子集），所有测试从它 import。**runner.js 必须直接复制标准模板 `run_home/tools/test-runner.js`**（含上报协议 `__vispReportTestResults`、`window.run` 暴露、2s 兜底）——禁止重写，避免漏掉上报协议（f46 教训：重写 runner 漏上报 → 测试 16 次 timeout）。

### 入口页

`test/test.html` 即全部测试入口（深色页面，✓绿 ✗红，分组缩进），零安装、零网络。

## 严禁创建任何 node/其他运行时测试入口

- ❌ 不得新建 `test/run-tests.mjs`、`test/n.mjs` 或任何 `.mjs`/`.js` node 测试入口脚本。
- ❌ 不得在 `package.json` 添加 `test` 脚本（如 `node --test`、`node test/...`）。
- ❌ 不得在测试文件或注释中引用/指示 `node test/...` 运行方式。
- ❌ 不得用 node API（`node:test`/`node:assert`/`process`）或第三方测试库。
- ❌ 不得用 osascript/JavaScriptCore 等本机运行时绕道执行测试代码。
- ❌ 不得用 `run_python` 复刻被测逻辑（如 Python 重写 `findMatches`/`mulberry32` 模拟验证）——逻辑验证只能通过 test.js 直接 import 被测模块（测试前置 Wave 0 已保证契约）。
- ✅ 唯一的测试入口是 `test/test.html`（浏览器打开）。

### 发现违禁入口立即清理

若发现项目里存在 node 测试入口或 `node test` 引用，**必须删除**并改为浏览器测试页，不得保留或继续使用。