---
name: work-plan
description: Use when the user has a completed design document and is ready to create an implementation work plan. Triggers include "写工作计划", "创建实施计划", "进入实施阶段", "开始执行", "怎么拆分任务". Converts design docs into wave-parallelized implementation steps with integration test cases. Each wave task is assigned to one fixer agent; tasks within a wave are file-disjoint and self-contained so multiple fixers can code in parallel. Self-contained - no external rules needed.
---

# Work Plan & Implementation Workflow

## 内建规则

本 skill 内置以下规则，无需外部配置即可使用。

### 工作计划审批

复杂任务必须制定工作计划并获用户批准后才可执行：

1. 将任务拆解为具体步骤
2. 创建工作计划文档
3. 向用户展示并等待审核确认
4. 用户确认后写入计划文件
5. 只有审核通过后才开始执行

**禁止未经审批直接开始执行复杂任务。**

---

## 适用场景

- 设计文档定稿后，进入实施阶段
- 需要将设计方案拆分为可执行的实现步骤
- 多模块/多包的并行开发规划
- 估算集成测试场景和并行度

**前置条件**：需要一份已定稿的设计文档作为输入。

## 工作流

### 第 0 步：判断复杂度

在进入工作流之前，先判断任务是否需要完整计划：

**需要工作计划的特征**：多模块/多包改动、新模块创建、架构级变更、实现涉及 3+ 文件。

**不需要工作计划的特征**：单文件修改、少量代码新增（<50 行）、bug 修复、配置调整。

不确定时，询问用户确认复杂度后再决定。

### 第 1 步：理解设计

1. 读取设计文档，理解所有模块职责和数据流
2. 确认各模块的依赖关系：哪些必须串行，哪些可以并行
3. 确认每个模块的**文件范围**（来自设计文档的文件隔离标注）--这是并行不冲突的前提

### 第 2 步：拆解为步骤

将实现工作拆解为步骤（Steps）和子步骤（Sub-steps）：

1. 每个子步骤对应一个独立的实现步骤（不写单元测试）
2. 按依赖关系排序：
   - 基础类型/接口定义 在最前（后续模块依赖它们）
   - 独立模块可以并行
   - 有依赖的模块必须串行
3. 每个子步骤列出具体的验收标准（集成测试在所有实现完成后统一编写）
4. **每个子步骤/任务必须满足 fixer 并行条件**：
   - **文件不重叠**：并行任务涉及的文件/目录集合两两不相交（校验设计文档的文件隔离标注）
   - **任务自包含**：任务描述必须包含完整上下文（目标、涉及文件、接口契约），fixer 无需读取其他任务即可独立完成
   - **粒度适中**：一个 fixer 任务 = 1~3 个文件、3~8 个子步骤（过大无法并行，过小协调成本高）

### 第 3 步：规划并行 Wave

按依赖关系将步骤组织为 Wave，**每个 Wave 内的并行任务数 = 可同时启动的 fixer agent 数量**：

- 同一 Wave 内的任务互不依赖、**文件互不重叠**，可以并行执行（每个任务分配一个 fixer）
- 不同 Wave 之间串行（后一个 Wave 依赖前一个 Wave 的输出）
- **依赖基础类型/接口的先行 Wave**：先完成共享类型/接口定义（通常 1 个任务），后续 Wave 才能并行
- 标注每个 Wave 的并行任务数量与**每个任务的 fixer 分配**（任务 A -> fixer 1，任务 B -> fixer 2 ...）
- **写冲突检查**：并行启动前必须再次确认各 fixer 任务的文件集合不相交

### 第 4 步：规划集成测试场景

所有实现完成后统一写集成测试（在 `test/` 目录下），验证整体功能。规划阶段需列出：

- 关键功能路径（happy path）：游戏核心循环能跑通
- 文字显示检查：UI 文字正确显示，无乱码、无缺失、无溢出
- 元素位置检查：UI 元素位置正确，无重叠、无错位
- 操作响应检查：按键/鼠标操作正常响应，游戏逻辑按预期工作
- 模块协作场景：多模块联合行为正确
- 边界情况：异常输入/状态不崩溃
- 用表格列出：| # | 集成测试场景 | 简明描述 |

### 第 5 步：规划游戏构建

所有实现和集成测试完成后，执行游戏构建。规划阶段需确认：

- **构建方式**：通过 `run_python` 工具运行 `.visp/tools/build_inline.py`
- **构建产物**：单个自包含 `index.html`（内联 CSS + JS）
- **源码约束检查**：确认无 `export default`、无重名声明、无循环依赖
- **验收标准**：`file://` 打开 `index.html` 确认游戏可玩（无黑屏、可交互）

详细构建规范见「游戏构建规范」章节。

### 第 6 步：输出计划文档

将完整计划写入文件并交给用户审阅。计划文档路径根据项目约定存放（如 `docs/plans/`）。

### 第 7 步：记录已知限制

将有意不做的事项、已知边界情况、后续优化方向记录到 TODO 文档。

---

## 工作计划结构

```
# <项目> 工作计划：<标题>

## 概述
（概要描述计划的目标和范围）

## 步骤 1：<步骤名称>
### 1a：<子步骤名称>
#### 📝 实现
（简要描述实现内容，不写代码）

### 1b：...
...

## Wave 并行策略（多 fixer 并行）

### Wave 0：基础类型/接口（1 个任务，串行）
任务 A: 0a -> 0b（共享类型/接口先行，后续 Wave 依赖）

### Wave 1：<名称>（N 个并行任务，并行启动 N 个 fixer）
任务 A: 1a -> 1b -> 1c        fixer 1（文件：path/A*）
任务 B: 2a -> 2b              fixer 2（文件：path/B*）
...

### Wave N：集成测试（可选，默认跳过）
任务 A: 写集成测试 -> 浏览器打开 test/test.html -> 用 get_test_results 工具确认全绿
（**默认跳过**：耗时且易超时。仅当用户明确要求时才安排此 Wave。）

### Wave N+1：游戏构建（1 个任务，串行，集成测试通过后）
任务 A: 运行 build_inline.py 构建 index.html

### Wave N+2：游戏验证（1 个任务，串行，构建完成后）
任务 A: 浏览器打开 index.html 确认游戏可玩（无黑屏、可交互、文字/位置/操作正常）
（**主 agent 验证以此为准**：打开 index.html + capture_game_preview 截图确认可玩，不强制运行集成测试。）

## 依赖关系总览
（ASCII 依赖图，标注串行/并行边界）

## 集成测试场景汇总
| # | 集成测试场景 | 简明描述 |

## 备注
（注意事项、已知问题、环境依赖）
```

---

## 拆分原则

1. **不使用 git**：不需要提交代码，不需要版本管理。
2. **类型/接口先行**：基础类型定义在实现之前（先行 Wave，解除后续并行依赖）
3. **依赖决定顺序**：被依赖的模块先做
4. **独立模块并行**：不同包或不同文件的独立模块可在同一个 Wave 中并行，**每个任务分配一个 fixer**
5. **文件零重叠**：并行 fixer 任务的文件/目录集合必须两两不相交--冲突任务要么合并、要么改派到串行 Wave
6. **任务自包含**：每个 fixer 任务描述必须完整（目标、文件、接口契约），无需读取其他任务
7. **集成测试验证整体**：所有实现完成后，用集成测试验证整体功能，不写单元测试
8. **最小可编译单元**：每个子步骤完成后的代码应该是可编译的
9. **子 agent 不做验证**：fixer 写完代码即完成，不静态检查、不运行代码、不"自查"。验收标准 = 代码已就绪。
10. **浏览器验证不分配给子 agent**：涉及打开 visp-desktop 抽屉/浏览器 UI 的验证步骤，**不得**放入 fixer 任务；统一归主 agent 的最终验证环节（子 agent 无 UI 操作能力，会卡死）。

---

## 游戏构建规范

### 根因

浏览器以 `file://` 直接打开 `index.html` 时，**外部** module 脚本（`<script type="module" src="...">`）会被 Chromium 的 CORS 策略**静默拦截且不触发 error 事件** -> 黑屏。

### 方案

构建期把所有 ES module 合并为**单个内联 `<script type="module">`**（无 `src`）嵌进 `index.html`。内联 module 无外部 fetch，浏览器不做来源检查，天然免疫 CORS 与 MIME 问题--这是「file:// 双击即玩」的根基。

### 构建方式

通过内置 **`run_python` 工具**执行沙箱版构建脚本（`.visp/tools/build_inline.py`，纯计算、无文件系统访问），文件 I/O 由现有工具完成：

1. `glob` 扫描 `js/**/*.js`（排除 `*.test.js`）-> 模块路径列表
2. `read_file` 读取每个模块内容
3. `run_python`：`files` 参数 = `{path: content}`（注入沙箱为 `files` 字典），`code` = 构建脚本内容（`.visp/tools/build_inline.py`），输出完整 `index.html` 内容
4. `write_file` 写入项目根 `index.html`
5. 可选 `files["__title__"]` 键指定 `<title>`
6. ⚠️ **构建脚本内容必须直接作为 `code` 参数传入**。沙箱不支持 `runpy`/`exec`/`eval`/`import` 加载脚本文件（monty 子集解释器无这些能力，且沙箱无文件系统），不得用 `runpy.run_path`、`exec(files[...])` 等方式间接加载。

### 构建产物

**单个自包含 `index.html`**（内联 CSS + 内联 module JS，含诊断条与错误捕获）。
- ⚠️ 修改 `js/**/*.js` 后**必须重跑构建**才能同步到 `index.html`--"编辑后忘记构建"是此方案典型坑。

### 源码约束（违反则构建报错退出）

- 禁用 `export default`（构建脚本不支持 default 导出）
- 各模块**顶层声明不得重名**（const/let/var/function/class）
- 模块依赖不得成环
- 游戏入口约定为 `js/main.js` 导出 `boot()`；构建后自动追加 `boot()` 调用
- `boot()` 启动成功后须调用 `window.__gameReady()` 隐藏诊断条

### 验收标准

发布前必须用浏览器以 **`file://` 协议直接打开构建产物 `index.html`**，确认游戏可玩（无黑屏、可交互）。**不得跳过、不得用 http 预览替代**。

### 黑屏防御（构建模板已内置）

- `#diag` 诊断条：HTML 阶段即生效，显示当前协议，游戏启动成功后自动隐藏--黑屏时能看到错误文本而非纯黑
- `window.onerror` 捕获（含脚本加载失败分支）写入诊断条
- 开发期若黑屏：先看诊断条错误文本 -> 再确认是否忘记构建

### 构建与测试的关系

- 测试页 `test/test.html` 自身使用外部 module（动态 `import`），**仍需 http preview 端点打开**；只有游戏主页面 `index.html` 是 `file://` 可玩的。两者职责不同，不冲突。
- 测试永远针对**源码 modules**；构建产物**不做测试入口**。
- 构建只在发布/交付前执行；开发迭代验证走测试页或 preview。

---

## 游戏验证规范

### 不做单元测试

开发过程中**不针对单个模块/函数写 `.test.js` 文件**，不写 `js/core/core.test.js` 这类与被测模块同目录的单元测试。

### 只做集成测试

所有实现完成后，在 `test/` 目录下写集成测试，验证多模块协作后的整体功能（而非单个函数行为）。集成测试必须检查：

- **文字显示**：UI 文字（标题、分数、提示、操作说明等）正确显示，无乱码、无缺失、无溢出。
- **元素位置**：UI 元素（按钮、面板、HUD 等）位置正确，无重叠、无错位、无超出画面。
- **操作响应**：按键/鼠标/触控操作正常响应，游戏逻辑（移动、攻击、菜单等）按预期工作。

### 测试运行器

项目自带 `test/runner.js`（零依赖原生 runner，提供 `test`/`describe`/`assert` 子集），所有测试从它 import。

### 入口页

`test/test.html` 即全部测试入口（深色页面，✓绿 ✗红，分组缩进），零安装、零网络。

### 运行方式

在 **visp-desktop 的预览抽屉中打开** `test/test.html`（通过 preview 端点，如 `GET /api/sessions/glm_5.2_ark_toC/preview/test/test.html`）--测试与游戏在同一浏览器引擎（WebView）环境中运行，行为一致；不依赖独立浏览器。

### 测试结果上报协议（必须遵守）

`get_test_results` 工具**不读取** `window.__testResults` / `window.__TEST_RESULTS__` / `#test-results` DOM / `document.title` 等猜测的全局变量。正确协议如下：

- daemon 的 preview 路由在 `test/*.html` 中注入 `TEST_BRIDGE_SCRIPT`，定义 `window.__vispReportTestResults({passed, failed, details})`。
- 测试页**必须调用** `window.__vispReportTestResults({ passed, failed, details })` 上报结果，由注入桥 `fetch` POST 到 `/api/sessions/{id}/test/results`。
- 字段：`passed`（通过数）、`failed`（失败数）、`details`（失败详情数组，可选）。
- 若测试页 10 秒内未上报，注入桥自动 POST `{timeout: true}`，`get_test_results` 会显示 `WARNING: Test timed out`。
- 建议：测试脚本在 IIFE 顶部设置 2s 兜底定时器调用上报函数，即使测试中途异常退出也能回传已收集结果。

### 验证职责分离

- **子 agent（fixer）**：只负责实现代码，不写测试。写完即完成，**不做任何验证**（不静态检查、不运行代码）。所有验证归主 agent。
- **主 agent**：负责浏览器验证。所有子 agent Wave 完成后，**由主 agent 打开 `index.html` 确认游戏可玩**（在 visp-desktop 预览抽屉打开，用 `capture_game_preview` 截图确认棋盘渲染、HUD、交互正常）。
- **浏览器集成测试（test/test.html）默认跳过**：`test/test.html` 的集成测试环节**默认不执行**（耗时且易超时）。主 agent 验证以"打开 index.html + 截图确认可玩"为准，**不强制**运行 `get_test_results`。仅当用户明确要求时才运行集成测试。
- **浏览器验证不是子 agent 的步骤**：work-plan 拆分时，子 agent 步骤的验收不含"打开抽屉验证"；该步骤归主 agent 的最终验证环节。

### 严禁创建任何 node/其他运行时测试入口

- ❌ 不得新建 `test/run-tests.mjs`、`test/n.mjs` 或任何 `.mjs`/`.js` node 测试入口脚本。
- ❌ 不得在 `package.json` 添加 `test` 脚本（如 `node --test`、`node test/...`）。
- ❌ 不得在测试文件或注释中引用/指示 `node test/...` 运行方式。
- ❌ 不得用 node API（`node:test`/`node:assert`/`process`）或第三方测试库。
- ✅ 唯一的测试入口是 `test/test.html`（浏览器打开）。

### 发现违禁入口立即清理

若发现项目里存在 node 测试入口或 `node test` 引用，**必须删除**并改为浏览器测试页，不得保留或继续使用。
