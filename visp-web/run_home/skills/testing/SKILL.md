---
name: testing
description: 游戏测试与验证工作流。Use when verifying game playability before delivery, taking screenshots to confirm rendering, investigating black-screen or visual issues reported by the user, or running integration tests and reading test results. Triggers include "测试", "验证", "验收", "黑屏", "截图", "vision", "get_test_results", "集成测试", "test.html". Covers the delivery verification flow (vision + real interaction), integration test protocol, and test page rules. Self-contained - no external rules needed.
---

# 游戏测试与验证工作流

## 适用场景

- 交付前验证游戏可玩（主流程，每个项目必走）
- 用户反馈黑屏/显示异常/交互失灵时排查验证
- 用户明确要求运行集成测试并获取结果

**前置条件**：构建已完成（`index.html` 已产出，见 `building` 技能）。

## 验证职责分离

- **子 agent（fixer 等）**：只负责实现代码，不做业务逻辑验证（可做语法级静态检查，与 AGENTS.md「子 agent 禁令」一致）。写完即完成。
- **主 agent**：承担全部验证。浏览器验证涉及 visp-desktop 预览抽屉/UI 操作，子 agent 无此能力--**不得**把验证步骤放入 fixer 任务。

## 交付验证流程（主流程，强制）

每个项目交付前，主 agent 必须按序执行：

1. **打开预览**：`open_game_preview` 打开 `index.html`，等待页面加载（约 3-5s）。
2. **截图**：`capture_game_preview` 截取当前画面（返回文本含截图路径与 `<image: path>` 标记）。
3. **视觉确认**：用 **`vision` 工具**查看截图。**调用时 prompt 中必须附带 `<image: 截图路径>` 标记**（复制上一步返回中的标记即可）--不带标记则 vision 子代理看不到图，验证无效。检查两类问题：
   - **结构正确性**：棋盘/场景渲染正常（非黑屏）、UI 文字正确、元素位置正确、整体布局符合设计。
   - **美术品质**：配色是否协调（对比度足够、颜色不脏）、宝石/元素是否精致可辨（有渐变/高光/光泽感，而非纯色扁平图形）、UI 是否有品质感（面板/字体处理）。
4. **审美迭代（上限 2 轮）**：若美术品质不达标（纯色扁平、配色脏、元素难辨认），让 vision 输出**具体改进点**（如"宝石为纯色圆形，缺高光与渐变"、"背景与棋盘对比度不足"），主 agent 按改进点修改渲染代码（参照 `building` 技能的精致绘制配方与设计文档美术规格），重建后重新截图验证。**最多迭代 2 轮**，达标或用尽轮次即进入下一步，防止无限打磨。
5. **可玩性结论**：综合截图确认结果，给出"可玩/不可玩"结论；不可玩则回到修复流程，**修复后必须重新构建并重新验证**。
6. **交付声明**：只有本流程全部通过后才可声称"已验收/已交付"。

**无效验证禁令**（历史教训，违反即视为未验证）：

- ❌ 禁止 python 像素采样分析 PNG 颜色统计（无法证明画面真实渲染）
- ❌ 禁止 `read_file` 读取图片文件（工具会直接报错拒绝；模型无法从二进制图片判断画面）
- ✅ 图片的唯一有效验证方式是 `vision` 工具

**黑屏排查顺序**：先看 `#diag` 诊断条错误文本 -> 核对 `building` 技能的构建后检查清单（boot 暴露/canvas id/忘记构建）-> 修复后重建并重新走本流程。

## 集成测试流程（可选，用户明确要求时）

日常交付验证以上方「交付验证流程」为准，**不强制**运行集成测试（耗时且易超时）。仅当用户明确要求时执行：

1. **测试页构建**：用 `run_esbuild` 工具（`test: true`）构建 `test/test.html`：`entry` 为测试入口（如 `test/test.js`，import 所有被测模块 + runner），`outfile` 为 `test/test.html`，`test: true` 生成测试页模板（`#results` 面板、`run()` 入口）。
2. **打开测试页**：在 visp-desktop 预览抽屉中打开 `test/test.html`（preview 端点）--测试与游戏在同一浏览器引擎环境中运行，行为一致；不依赖独立浏览器。
3. **获取结果**：等待约 12s 后调用 `get_test_results` 工具获取结果。**结果获取必须走 `get_test_results`**，禁止用像素采样分析测试页截图获取结果（截图仅用于确认页面渲染/布局）。
4. **失败处理**：结果有失败用例时，逐个修复后重建测试页并重新获取结果，直到全部通过。

### 测试结果上报协议（测试页必须遵守）

`get_test_results` 工具不读取任何猜测的全局变量。正确协议：

- daemon 的 preview 路由在 `test/*.html` 中注入 `TEST_BRIDGE_SCRIPT`，定义 `window.__vispReportTestResults({passed, failed, details})`。
- 测试页**必须调用** `window.__vispReportTestResults({ passed, failed, details })` 上报结果（passed 通过数 / failed 失败数 / details 失败详情数组，可选）。
- 若测试页 10 秒内未上报，注入桥自动 POST `{timeout: true}`，`get_test_results` 显示 `WARNING: Test timed out`。
- **必须**：测试脚本在 IIFE 顶部设置 2s 兜底定时器调用上报函数，即使测试中途异常退出也能回传已收集结果（幂等：重复调用只上报一次）。

## 测试编写规范

### 不做单元测试

开发过程中**不针对单个模块/函数写 `.test.js` 文件**（如 `js/core/core.test.js` 这类与被测模块同目录的单元测试）。

### 只做集成测试

所有实现完成后，在 `test/` 目录下写集成测试，验证多模块协作后的整体功能（而非单个函数行为）。集成测试必须覆盖：

- **文字显示**：UI 文字（标题、分数、提示、操作说明等）正确显示，无乱码、无缺失、无溢出。
- **元素位置**：UI 元素（按钮、面板、HUD 等）位置正确，无重叠、无错位、无超出画面。
- **操作响应**：按键/鼠标/触控操作正常响应，游戏逻辑按预期工作。

### 测试运行器

项目自带 `test/runner.js`（零依赖原生 runner，提供 `test`/`describe`/`assert` 子集），所有测试从它 import。

### 入口页

`test/test.html` 即全部测试入口（深色页面，✓绿 ✗红，分组缩进），零安装、零网络。

## 严禁创建任何 node/其他运行时测试入口

- ❌ 不得新建 `test/run-tests.mjs`、`test/n.mjs` 或任何 `.mjs`/`.js` node 测试入口脚本。
- ❌ 不得在 `package.json` 添加 `test` 脚本（如 `node --test`、`node test/...`）。
- ❌ 不得在测试文件或注释中引用/指示 `node test/...` 运行方式。
- ❌ 不得用 node API（`node:test`/`node:assert`/`process`）或第三方测试库。
- ❌ 不得用 osascript/JavaScriptCore 等本机运行时绕道执行测试代码。
- ✅ 唯一的测试入口是 `test/test.html`（浏览器打开）。

### 发现违禁入口立即清理

若发现项目里存在 node 测试入口或 `node test` 引用，**必须删除**并改为浏览器测试页，不得保留或继续使用。