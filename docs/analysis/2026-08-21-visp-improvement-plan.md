# visp-desktop 生成过程修复/提升方案

- 日期：2026-08-21
- 依据：`2026-08-21-visp-generation-analysis.md`（分析报告）+ 原始日志
- 目标：解决生成过程慢、产出质量低、测试效率低下三大问题

## 0. 问题与方案总览

| # | 问题 | 根因 | 方案 | 优先级 |
|---|---|---|---|---|
| P1 | 生成慢（58.8 分钟） | fixer 子 agent 串行耗时 37.4 分钟（占 64%） | fixer 并行化 + 任务粒度优化 | 🔴 高 |
| P2 | 生成慢 | LLM 上下文巨大（795 万 input，单次最高 10.6 万） | 上下文管理优化 | 🔴 高 |
| P3 | 测试效率低 | run_esbuild 构建测试页缺 `test:true` → boot() bug | run_esbuild 自动推断 test 模式 | 🔴 高 |
| P4 | 测试效率低 | 测试反复失败 + 反复重试（5 轮） | fixer 阶段基础验证 + 测试机制优化 | 🟡 中 |
| P5 | 测试效率低 | 文件系统错误（test 目录不存在） | run_esbuild 自动创建输出目录 | 🟡 中 |
| P6 | 质量低 | fixer 子 agent 不验证，逻辑 bug 到集成测试才暴露 | fixer 阶段增加基础验证 | 🟡 中 |

---

## P1：fixer 子 agent 串行耗时 37.4 分钟

### 数据证据

- fixer 11 次调用，总耗时 2241.3s（37.4 分钟），平均 203.8s
- 最慢 fixer #1 达 779s（13 分钟）
- 总耗时 58.8 分钟中，fixer 占 64%

### 根因

1. **fixer 调用是阻塞的**：主 agent 等 fixer 完成才继续，11 个 fixer 串行累计。
2. **fixer 任务粒度大**：每个 fixer 实现一个完整模块（board.js、game.js、renderer.js 等），需要大量 LLM 推理。
3. **同 Wave 并行未真正生效**：设计上"同 Wave 并行"，但实际执行可能串行。

### 方案

1. **真正并行化同 Wave 的 fixer**：确认 orchestrator 是否真正并发启动同 Wave 的 fixer。若串行，改为并发（`tokio::spawn` 或并行任务）。
2. **细化 fixer 任务粒度**：把大模块拆成更小的子任务（如 board.js 拆成"规则引擎"+"特殊块"），减少单次 fixer 的推理量。
3. **fixer 上下文精简**：fixer 任务描述只包含必要信息（接口契约、文件范围），不携带无关上下文。

### 验证

- 同 Wave fixer 并发执行，总耗时显著下降（目标 <20 分钟）
- 单次 fixer 耗时 <2 分钟

---

## P2：LLM 上下文巨大（795 万 input tokens）

### 数据证据

- 214 次 LLM 调用，总 input 7,952,058（每次平均 37,159）
- 单次最高 106,605 tokens（行 370，构建 index.html 前）
- 测试环节每次调用普遍 7 万+ tokens（行 493-521）
- read_file 107 次（最多工具调用）

### 根因

1. **重复读取文件**：read_file 107 次，大量重复读取同一文件（如 config.js、board.js 被反复读取）。
2. **上下文累积**：每次 LLM 调用携带全部历史上下文，测试反复重试时上下文不断膨胀。
3. **cache 利用率不足**：cache read 337 万，但 input 795 万，说明大量 token 未命中缓存。

### 方案

1. **减少重复读取**：agent 应复用已读取的文件内容，避免反复 read_file 同一文件。
2. **上下文压缩**：对长历史进行摘要/截断，避免上下文无限膨胀。
3. **优化 cache 利用**：确保系统 prompt 和常用上下文命中缓存（cache read 占比提升）。

### 验证

- 单次 LLM 调用 input tokens 显著下降（目标 <3 万）
- read_file 次数减少（目标 <50 次）
- cache read 占比提升

---

## P3：run_esbuild 构建测试页缺 `test:true` → boot() bug

### 数据证据

- 主日志行 374、378、441、480、493：所有 run_esbuild 构建 test.html 的调用都缺 `test:true`
- 行 409：`ReferenceError: Can't find variable: boot`（test.html 用了 boot() 入口，但 run-tests.js 只有 run()）

### 根因

agent 调用 `run_esbuild` 构建测试页时，不知道需要传 `test:true`。虽然 work-plan 技能已说明，但 agent 未遵循。

### 方案

**run_esbuild 工具自动推断 test 模式**（最可靠，不依赖 agent 遵循文档）：
- 当 `outfile` 以 `test/` 开头（如 `test/test.html`）时，自动启用 test 模式（`run()` 入口 + `#results` 面板）
- 或当 `entry` 路径含 `test` 时自动推断
- 保留 `test` 参数作为显式覆盖

### 验证

- 构建 test/test.html 时自动用 run() 入口，不再出现 boot() ReferenceError
- 单元测试覆盖自动推断逻辑

---

## P4：测试反复失败 + 反复重试（5 轮）

### 数据证据

- get_test_results 结果序列：No results → No results → 2212/5(boot bug) → 2170/24 → 2179/22 → 2261/0
- 每次测试 sleep 12 秒 + 反复 open_game_preview + get_test_results

### 根因

1. **boot() bug** 导致测试页构建错误（第 3 轮）。
2. **真实逻辑 bug**（T4/T7/T8）导致测试反复失败（第 4、5 轮）。
3. **测试结果上报慢**：每次 sleep 12 秒等上报。

### 方案

1. **修复 P3**（boot() bug）后，测试页构建正确，减少无效轮次。
2. **fixer 阶段基础验证**（见 P6）：在 fixer 阶段发现逻辑 bug，减少集成测试阶段的反复。
3. **测试结果上报优化**：减少 sleep 等待（如缩短上报间隔或主动轮询）。

### 验证

- 测试轮次从 5 轮降到 ≤2 轮
- 测试环节总耗时显著下降

---

## P5：文件系统错误（test 目录不存在）

### 数据证据

- `failed to write .../test/test.html: No such file or directory (os error 2)`
- `Path resolution failed: No such file or directory`

### 根因

run_esbuild 写文件时不创建父目录，test 目录不存在时失败。

### 方案

**run_esbuild 自动创建输出目录**：写文件前 `create_dir_all(outfile.parent())`。

### 验证

- 构建 test/test.html 时自动创建 test 目录，不再报文件系统错误
- 单元测试覆盖目录创建

---

## P6：fixer 子 agent 不验证，逻辑 bug 到集成测试才暴露

### 数据证据

- 测试反复失败暴露 T4/T7/T8 等真实逻辑 bug
- AGENTS.md 规定"子 agent 写完即完成，不验证"

### 根因

fixer 子 agent 不验证，逻辑 bug 到集成测试阶段才暴露，需要主 agent 反复修复。

### 方案

1. **fixer 阶段增加基础验证**：fixer 写完代码后，至少做语法检查（如 `node --check` 或 esbuild 解析），确保代码可解析。
2. **保留"不运行完整测试"原则**：fixer 不做完整集成测试（避免耗时），但做基础语法/结构检查。
3. **接口契约校验**：fixer 完成后，主 agent 校验模块导出是否符合契约（快速、低成本）。

### 验证

- 集成测试阶段的逻辑 bug 显著减少
- fixer 阶段增加的基础验证耗时可控（<10s）

---

## 实施优先级

### 第一批（🔴 高，立即可做，收益最大）
- P3：run_esbuild 自动推断 test 模式 + 自动创建输出目录（工具修复，改动小）
- P5：run_esbuild 自动创建输出目录（与 P3 一起做）

### 第二批（🟡 中）
- P1：fixer 并行化 + 任务粒度优化
- P2：上下文管理优化
- P6：fixer 阶段基础验证

### 第三批（🟢 低）
- P4：测试结果上报优化

---

## 验收标准

1. **生成时间**：总耗时从 58.8 分钟降到 <30 分钟
2. **测试轮次**：从 5 轮降到 ≤2 轮
3. **测试页构建**：不再出现 boot() ReferenceError
4. **文件系统错误**：不再出现 test 目录不存在错误
5. **LLM 上下文**：单次调用 input tokens 显著下降
