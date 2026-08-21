# visp 性能与质量修复 — 实施计划

- 日期：2026-08-21
- 状态：待审核
- 关联设计：`docs/design/2026-08-21-visp-performance-quality-fix-design.md`
- 目标仓库：`/Users/laonger/Documents/Work/self/coding_agent/game/`

## 概述

按设计文档 9 个修复点实施。Rust 代码修改 4 项（P2/P3/P4/P1 后端无关）、前端 1 项（P1）、配置 2 项（Q1-Q3 合并、Q4+T1 合并）。全部遵循 TDD：先写测试（红）→ 最小实现（绿）→ 类型检查 → 重构 → 提交。

## Wave 并行策略

### Wave 0：Rust 代码修改（4 个并行任务，文件零重叠）

| 任务 | 修复 | 文件范围 | 测试策略 |
|---|---|---|---|
| A | P2 enable_thinking 透传 | `crates/visp-llm/src/openai.rs`（+测试） | 单测：extra 含 enable_thinking 时请求体含该字段；不含时不出现 |
| B | P3 DB 轻量查询 | `crates/visp-core/src/session.rs`、`crates/visp-db/src/store.rs`、`crates/visp-core/src/agent_loop.rs`（+测试） | 单测：get_system_prompt 只返回模板；agent_loop 改用后行为不变 |
| C | P4 裁剪参数可配置 | `crates/visp-context/src/lib.rs`、`crates/visp-daemon/src/main.rs`（+测试） | 单测：新参数生效（head/tail/tool 截断）；默认值 8000 |
| D | P1 前端 URL 编码 | `visp-web/src/components/chat/GamePreviewDrawer.vue`（+组件测试） | 单测：路径逐段编码，斜杠保留；iframe 错误上报 |

**依赖**：A/B/C/D 互不依赖，可并行。B 涉及 trait 修改，需同步更新所有 SessionStore 实现（Sqlite + 内存 + 测试 mock）。

### Wave 1：配置修改（2 个并行任务，文件零重叠）

| 任务 | 修复 | 文件范围 | 验收 |
|---|---|---|---|
| E | Q1+Q2+Q3 | `visp-web/run_home/AGENTS.md` | 子 agent 允许语法自查；禁像素采样；TODO 质量门 |
| F | Q4+T1 | `visp-web/run_home/skills/work-plan/SKILL.md` | fixer 强制拆分规则；测试走 get_test_results |

### Wave 2：集成验证（串行）

1. `cargo test` 全绿
2. `cargo clippy -- -D warnings` 0 警告
3. `cargo fmt -- --check` 通过
4. visp-web 前端构建通过（vite build / tsc）
5. 实测预览 URL：`.../preview/test/test.html` 与 `.../preview/test%2Ftest.html` 均返回 200，测试页渲染
6. 配置审查：run_home 文档修改符合设计

## 各任务验收标准

### 任务 A（P2）
- 红：测试断言 extra 含 `enable_thinking=true` 时请求体 JSON 含 `"enable_thinking": true`
- 绿：build_openai_request 透传
- 边界：extra 无该键时不添加；非法值忽略

### 任务 B（P3）
- 红：测试断言 get_system_prompt 返回模板且不加载消息
- 绿：trait 新增方法 + Sqlite 实现 + agent_loop 改用
- 边界：session 不存在时返回错误；所有 SessionStore 实现同步

### 任务 C（P4）
- 红：测试断言自定义 head/tail/tool 截断参数生效
- 绿：DefaultContextTrimmer 字段可注入 + daemon 实例化读取配置
- 边界：默认值保持向后兼容（head=5/tail=10）；tool 截断默认 8000

### 任务 D（P1）
- 红：测试断言 `test/test.html` 编码后为 `test/test.html`（斜杠保留）
- 绿：逐段编码 + iframe @error 上报
- 边界：空路径、根路径、多级路径

### 任务 E（Q1-Q3）
- 验收：AGENTS.md 三处规则修改到位，无代码测试

### 任务 F（Q4+T1）
- 验收：work-plan SKILL.md 拆分规则与测试规范修改到位，无代码测试

## 提交策略

- 每个任务完成后独立 commit（conventional commits：`fix(llm): ...` / `perf(core): ...` / `fix(web): ...` / `docs(run_home): ...`）
- 提交前必须通过该任务相关测试 + 类型检查

## 备注

- P1 前端修复后需实测两种 URL 形式；若后端 axum 对未编码斜杠仍有问题，追加后端解码兼容（记录为后续项）
- 不做 LLM 摘要（设计文档 §4 决策）
- 不修改 `crates/visp-tools/`（测试工具本身无 bug）