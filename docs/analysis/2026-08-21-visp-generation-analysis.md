# visp-desktop 生成过程分析报告

- 日期：2026-08-21
- 项目：`/Users/laonger/aipywork/untitled folder 18`（钻石迷情 Diamond Rush 复刻）
- 分析对象：visp-desktop 生成该项目的完整过程
- 数据来源：
  - `f5a5c583-e8fa-4de5-ac32-71d5a469f187.csv`（主日志，520 行，2.4MB）
  - `sql-results.csv`（OpenTelemetry 追踪数据，186 行，185KB）

## 1. 总体数据

| 指标 | 数值 | 说明 |
|---|---|---|
| **总耗时** | 58.8 分钟（3526s） | 从首个事件到末个事件 |
| **LLM 调用** | 214 次 | assistant 行数 |
| **总 input tokens** | 795 万 | 每次平均 3.7 万 |
| **总 output tokens** | 30.7 万 | |
| **cache read** | 337 万 | |
| **工具调用** | 270 次 | tool 行数 |

## 2. 生成过程慢的原因（58.8 分钟）

### 2.1 核心瓶颈：fixer 子 agent 耗时 37.4 分钟，占 64%

**数据证据**（主日志工具耗时聚合）：

| 工具 | 调用次数 | 总耗时 | 平均耗时 |
|---|---|---|---|
| **fixer（子 agent）** | 11 | **2241.3s（37.4 分钟）** | **203.8s** |
| bash | 53 | 63.6s | 1.2s |
| vision | 4 | 6.1s | 1.5s |
| run_esbuild | 7 | 0.4s | 0.1s |
| 其他（read_file/edit_file/glob 等） | 195 | <1s | <0.1s |

**fixer 子 agent 耗时分布**（极不均匀）：

| fixer | 耗时 | 说明 |
|---|---|---|
| #1 | 779s（13 分钟） | 最慢 |
| #2 | 388s（6.5 分钟） | |
| #3 | 375s（6.3 分钟） | |
| #4 | 326s（5.4 分钟） | |
| #5 | 124s（2.1 分钟） | |
| #6 | 101s（1.7 分钟） | |
| #7 | 52s（0.9 分钟） | |
| #8 | 39s（0.6 分钟） | |
| #9 | 23s（0.4 分钟） | |
| #10 | 21s（0.4 分钟） | |
| #11 | 11s（0.2 分钟） | |

**根因**：
1. **fixer 子 agent 是串行瓶颈**：虽然设计上"同 Wave 并行"，但 fixer 调用本身是阻塞的（主 agent 等 fixer 完成）。11 个 fixer 串行累计 37 分钟。
2. **LLM 上下文巨大**：每次 LLM 调用平均 3.7 万 input tokens，总 795 万。fixer 子 agent 需要读取大量文件（read_file 107 次）、反复理解上下文。
3. **fixer 任务复杂**：每个 fixer 实现一个完整模块（board.js、game.js、renderer.js 等），需要大量 LLM 推理。

### 2.2 LLM 消耗巨大

**数据证据**（主日志 assistant 行 token 聚合）：
- 214 次 LLM 调用
- 总 input tokens：7,952,058（每次平均 37,159）
- 总 output tokens：307,473
- 总 cache read：3,369,984

**根因**：每次 LLM 调用都携带巨大上下文（3.7 万 input tokens），说明上下文管理效率低——大量重复读取文件、重复理解模块。

## 3. 测试效率低下的原因（约 20 分钟反复重试）

### 3.1 boot() bug（关键问题）

**现象**：`get_test_results` 返回 `ReferenceError: Can't find variable: boot`。

**数据证据**（主日志行 409）：
```
Passed: 2212
Failed: 5

JS Errors (1):
  - ReferenceError: Can't find variable: boot (http://127.0.0.1:8080/api/sessions/.../preview/test%2Ftest.html?_=2:3280)
```

**根因**：agent 调用 `run_esbuild` 构建 test/test.html 时**没有传 `test: true` 参数**，导致 run_esbuild 用了**游戏模式**（`boot()` 入口），但 run-tests.js 导出的是 `run()`，没有 `boot()`。浏览器执行时报 `ReferenceError: Can't find variable: boot`。

**数据证据**（主日志行 374、378、441、480、493，所有 run_esbuild 构建 test.html 的调用都缺 test:true）：
```
{"entry": "js/test/run-tests.js", "outfile": "test/test.html", "title": "钻石迷情逻辑测试"}
```

### 3.2 测试反复失败 + 反复重试

**数据证据**（主日志 get_test_results 结果序列）：

| 轮次 | 行号 | 结果 |
|---|---|---|
| 1 | 383 | `No test results available`（结果没上报） |
| 2 | 387 | `No test results available`（结果没上报） |
| 3 | 409 | `Passed: 2212, Failed: 5` + boot() ReferenceError |
| 4 | 449 | `Passed: 2170, Failed: 24`（真实逻辑 bug） |
| 5 | 487 | `Passed: 2179, Failed: 22` |
| 6 | 500 | `Passed: 2261, Failed: 0`（通过） |

**根因**：
1. **boot() bug** 导致测试页构建错误（第 3 轮）。
2. **真实逻辑 bug**（T4 有效交换、T7 金钻清除、T8 炸弹倒计时等）导致测试反复失败（第 4、5 轮），agent 反复修复 → 重建 → 测试。
3. **每次测试都要 sleep 12 秒**（等测试执行上报）+ 反复 open_game_preview + get_test_results。

### 3.3 文件系统错误

**数据证据**（主日志 tool 结果）：
- `Failed to rename temp file: No such file or directory (os error 2)`
- `Path resolution failed: No such file or directory (os error 2)`
- `failed to write /Users/laonger/aipywork/untitled folder 18/test/test.html: No such file or directory (os error 2)`

**根因**：test 目录不存在，agent 需要先 `mkdir -p test` 才能写 test.html。这增加了额外的 bash 调用和重试。

## 4. 产出质量低的原因

1. **测试反复失败暴露逻辑 bug**：T4（有效交换）、T7（金钻清除）、T8（炸弹倒计时）等真实逻辑错误，说明 fixer 生成的代码质量不高，需要多轮修复。
2. **boot() bug 说明工具使用不当**：agent 不知道 run_esbuild 需要 `test: true`，导致测试页构建错误。
3. **fixer 子 agent 不验证**：AGENTS.md 规定"子 agent 写完即完成，不验证"，导致逻辑 bug 到集成测试阶段才暴露，需要主 agent 反复修复。

## 5. 核心结论

### 慢的原因
1. **fixer 子 agent 串行执行 37 分钟**（占 64%），LLM 上下文巨大（795 万 input tokens）。
2. **测试反复失败 + 反复重试**（约 20 分钟）。

### 质量低的原因
1. **fixer 子 agent 不验证**，逻辑 bug 到集成测试才暴露。
2. **boot() bug**（run_esbuild 没传 test: true）。
3. **测试反复失败暴露的代码质量问题**。

### 测试效率低的原因
1. **boot() bug** 导致测试页构建错误。
2. **每次测试 sleep 12 秒 + 反复重试**。
3. **文件系统错误**（test 目录不存在）。

## 6. 优化建议

1. **run_esbuild 工具使用**：确保 agent 构建测试页时传 `test: true`（work-plan 技能已说明，但 agent 未遵循，需强化）。
2. **fixer 并行化**：真正并行执行同 Wave 的 fixer，减少串行瓶颈。
3. **上下文管理**：减少重复读取文件，优化 LLM 上下文。
4. **测试效率**：减少 sleep 等待，优化测试结果上报机制。
5. **fixer 质量**：在 fixer 阶段增加基础验证（如语法检查），减少集成测试阶段的反复修复。
