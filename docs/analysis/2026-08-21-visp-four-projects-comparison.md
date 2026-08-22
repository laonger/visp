# visp 生成五项目对比分析（folder 19 → 23）

- 日期：2026-08-21
- 关联：`docs/analysis/2026-08-21-visp-diamond-game-diagnosis.md`（f19 诊断）、`docs/design/2026-08-21-visp-performance-quality-fix-design.md`（修复设计）
- 日志：`945d5044-*.csv`（f19）、`17c1b0dc-*.csv` + `17c1b0dc-*-trace.csv`（f22）、`6da971c4-*.csv` + `6da971c4-*-trace.csv`（f23）

## 背景

f19（untitled folder 19）诊断出三大问题：生成慢（75.4 min）、质量低（5 次返工）、测试低效（测试桥失效）。随后实施 9 项修复（P1-P4 代码 + Q1-Q4/T1 配置），并在 f21 后追加强制 design/plan 流程与验证规则。f20-f23 为修复后的连续验证项目。

## 五项目指标对比

| 指标 | f19 | f20 | f21 | f22 | f23 |
|---|---|---|---|---|---|
| 会话时间 | 08-21 白天 | 20:21 | 21:13 | 23:46 | 08-22 00:06 |
| 总时长 | 75.4 min | 32.4 min | 28.3 min | 8.5 min | **8.8 min** |
| 输入 tokens | 13.68M | 10.15M | 2.38M | 2.39M | **2.09M** |
| 缓存命中率 | 30% | 61% | 79% | 82% | **64%** |
| 工具调用 | 235 | 161 | 63 | 81 | 75 |
| fixer 平均耗时 | 211s | 215s | 93s | 66s | **51s** |
| skill 调用 | 1 | 0 | 0 | 2 | **2** |
| 用户审批 | 有 | 无 | 无 | 有 | **有** |
| design/plan 文档 | PLAN.md | 无 | DESIGN.md | docs/design + docs/plans | **docs/design + docs/plans** |
| get_test_results | 4 次全失败 | 14 次 | 0 次 | 0 次 | 0 次 |
| vision 验证 | 4 次 | 3 次 | 1 次 | 4 次 | **1 次** |
| 用户 bug 反馈 | 5 次 | 3 次 | 2 次（黑屏×2） | 0 次 | **1 次（黑屏）** |
| 最终状态 | 可玩有 bug | 可玩有 bug | 黑屏失败 | 成功交付 | **修复后正常** |

## 修复项验证结果

| 修复 | 验证结论 |
|---|---|
| P1 预览 URL 编码（测试桥恢复） | f20 get_test_results 14 次可用（f19 全失败）✅ |
| P2 enable_thinking 透传 | 已实现，未在会话中显式验证（模型默认行为） |
| P3 DB 轻量查询 | 已实现，f20-f22 输入 tokens 大幅下降（13.68M→2.39M）✅ |
| P4 裁剪参数可配置 + 截断 8000 | 已实现，f20-f22 盲人摸象式重读消失 ✅ |
| 百炼隐式缓存 | f19 30% → f22 82%，成本与延迟显著下降 ✅ |
| Q1 子 agent 语法自查 | 已配置，fixer 平均耗时 211s→66s ✅ |
| Q2 禁像素采样 + Q2b 禁 read_file 读图 | f22 用 vision 4 次验证，无无效验证 ✅ |
| Q3 TODO 验证门槛 | f22 TODO 标记与交付一致 ✅ |
| Q4 fixer 强制拆分 | f22 6 个 fixer 任务（f19 5 个），单任务更小更快 ✅ |
| T1 测试走 get_test_results | 已配置（f22 未运行集成测试，按 skill 默认跳过） |
| 强制 design/plan/审批（f21 后追加） | f22 完整执行：technical-design → work-plan → 用户审批 ✅ |

## 关键结论

1. **性能**：时长 75.4→8.5/8.8 min（快 8.6 倍），输入 tokens -85%，缓存命中 30%→64-82%。主因：百炼隐式缓存 + 上下文裁剪优化 + fixer 拆分。
2. **流程**：强制 design/plan/审批规则在 f22、f23 连续生效——skill 调用 2 次、docs/design + docs/plans 产出、用户审批环节齐全。
3. **质量**：f22 零 bug 反馈；f23 黑屏（canvas id 不匹配，f21 同类问题）在会话内修复。f21 的黑屏失败（boot 作用域 + read_file 读图无效验证）已通过追加规则堵住；f23 后追加 read_file 图片返回错误（工具层）与 canvas id 确认规则。
4. **测试**：测试桥（get_test_results）在 f20 恢复可用；f22/f23 按 skill 约定默认跳过集成测试（主 agent 以截图+vision 验证为准）。

## 遗留项

- f22/f23 未运行集成测试（get_test_results 0 次）——按 work-plan skill 约定"默认跳过"，但测试桥可用性未在 f22/f23 复验。
- enable_thinking 透传未在真实会话中验证（需配置 enable_thinking=false 观察无 thinking-only 续轮）。
- f23 黑屏（canvas id）与 read_file 读图问题已通过工具层+规则修复，需 f24 验证。
- 仓库既有 fmt 问题（agent.rs、esbuild.rs、test_results.rs、preview.rs、build.rs、daemon.rs）未清理。