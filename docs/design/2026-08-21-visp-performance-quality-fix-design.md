# visp 性能与质量修复 — 设计文档

- 日期：2026-08-21
- 状态：待审核
- 关联诊断：`docs/analysis/2026-08-21-visp-diamond-game-diagnosis.md`
- 目标仓库：`/Users/laonger/Documents/Work/self/coding_agent/game/`（Cargo workspace）

## 1. 背景与目标

基于「钻石迷情」生成会话（75.4 min，输入 13.68M tokens / 输出 0.28M，49:1）的诊断，本次修复覆盖全部根因，目标：

1. **性能**：降低 LLM 输入 token 与等待时间（缓存、thinking 续轮、DB 重载、上下文裁剪）
2. **质量**：修复验证链断裂导致的交付质量低（预览黑屏、像素采样冒充验收、子 agent 不验证）
3. **测试效率**：修复测试桥失效（get_test_results 4 次全部失败），恢复浏览器测试通道

## 2. 问题根因与修复点映射

| # | 根因 | 修复点 | 类型 |
|---|---|---|---|
| P1 | 预览 URL 编码错误 → iframe 黑屏 → 测试桥失效 | 前端预览 URL 构造 | 代码（前端） |
| P2 | thinking-only 续轮导致额外整轮重发 | enable_thinking 透传 | 代码（Rust） |
| P3 | 每轮 DB 全量重载历史 | 轻量查询 system_prompt | 代码（Rust） |
| P4 | tool 输出截断 2000 字符 → 盲人摸象重读；裁剪参数不可配 | 裁剪参数可配置 + 截断提高 | 代码（Rust） |
| Q1 | 子 agent 不验证 → bug 堆积 | 放宽为语法级自查 | 配置（run_home） |
| Q2 | 像素采样冒充视觉验证 | 强制 vision + 真实交互验证 | 配置（run_home） |
| Q3 | TODO 虚假完成标记 | 验证通过才可标 [x] | 配置（run_home） |
| Q4 | fixer 任务粒度过大（16.5 min 串行） | 强制拆分规则 | 配置（run_home） |
| T1 | 测试运行方式低效（sleep+像素分析） | 规范为 get_test_results | 配置（run_home） |

## 3. 修复方案详细设计

### P1 预览 URL 编码修复（最高优先级，测试链路的咽喉）

**现状**：`GamePreviewDrawer.vue` 用 `encodeURIComponent(file)` 构造 iframe src，`test/test.html` 被编码为 `test%2Ftest.html`。axum 0.8 通配路由 `/{*file_path}` 对 `%2F` 的匹配/解码存在风险，导致 404 → iframe 全黑 → 测试桥永不注入 → `get_test_results` 永远 "No test results available"。

**方案**：前端改为**逐路径段编码**——按 `/` 拆分后对每段 `encodeURIComponent`，再以 `/` 拼接，保持斜杠为路径分隔符。同时给 iframe 增加 `@error` 处理与加载失败上报，让"黑屏"可观测。

**备选**：后端路由改为接受 `%2F`（axum 通配符对编码斜杠的解码行为需实测）。前端修复更简单、风险更低，优先前端。

**验证**：浏览器直接打开 `.../preview/test/test.html` 与 `.../preview/test%2Ftest.html` 对比返回码；修复后测试页渲染 + `get_test_results` 返回真实结果。

### P2 enable_thinking 透传（消除 thinking-only 续轮）

**现状**：`build_openai_request`（openai.rs）不透传 `enable_thinking`。百炼 DeepSeek v4-pro/v4-flash 默认开启 thinking，thinking 耗尽输出预算后 `agent_loop.rs:828-867` 触发额外整轮重发（每轮全量历史，代价巨大）。

**方案**：`build_openai_request` 从 `config.extra` 读取 `enable_thinking`（字符串 "true"/"false"），存在则透传到请求体顶层。配置侧（daemon.toml / 模型配置）可设 `enable_thinking=false` 关闭思考。

**边界**：仅对支持该参数的服务端生效（百炼 DeepSeek 混合思考模型）；`deepseek-r1` 等"仅思考"模型忽略此参数，行为不变。

**验证**：配置 `enable_thinking=false` 后，会话日志无 thinking-only 续轮事件。

### P3 DB 全量重载优化

**现状**：`agent_loop.rs:231` 每轮迭代调用 `sm.get(sid)`，Sqlite 实现（store.rs:76-88）全量加载所有消息，返回值仅用于取 `system_prompt_template`（agent_loop.rs:254-257）。

**方案**：`SessionStore` trait 新增轻量方法 `get_system_prompt(session_id) -> Result<String>`；Sqlite 实现只 `SELECT system_prompt_template`（session_repo 已有现成 SQL 结构）；`setup_iteration` 改用该方法。

**影响**：每轮迭代省去全量消息加载（消息越多收益越大）。内存态 `ctx.history` 不受影响（仍由 append_message 维护）。

**验证**：cargo test 全绿；日志确认每轮不再触发全量读库。

### P4 上下文裁剪参数可配置 + tool 输出截断提高

**现状**：`DefaultContextTrimmer` 硬编码 HEAD 5 轮 / TAIL 10 轮 / tool 输出 2000 字符。2000 字符截断导致主 agent 对同一文件 8 次分段重读（盲人摸象）。

**方案**：
1. `DefaultContextTrimmer` 字段（head_turns/tail_turns/tool_output_max_chars）支持从配置注入（daemon 实例化处读取配置）；
2. `tool_output_max_chars` 默认从 2000 提高到 8000（覆盖常见文件片段，减少重读）；
3. **不做 LLM 摘要**（决策见 §5）：摘要引入额外 LLM 调用延迟与成本，且质量不可控，收益不确定。

**验证**：cargo test 全绿；裁剪行为符合新参数。

### Q1 子 agent 验证策略放宽（run_home/AGENTS.md）

**现状**：AGENTS.md 强制"子 agent 写完即完成、严禁运行被测代码"→ fixer 产出无任何自查，低级错误（语法、未定义变量、接口不匹配）全部堆积到主 agent 验证阶段。

**方案**：禁令放宽为：
- ✅ 允许**语法级静态检查**（如 `node --check`、esbuild 构建校验），不运行被测代码；
- ❌ 仍禁止运行被测代码（node/python 执行、导入模块）、禁止业务逻辑验证；
- 验证职责仍归主 agent（浏览器集成测试）。

### Q2 主 agent 验证方式规范（run_home/AGENTS.md）

**现状**：主 agent 用 python 解析 PNG 像素颜色统计冒充视觉验证，声称"验收通过"但实际黑屏。

**方案**：明确禁止像素采样分析；验证必须用 `vision` 工具查看截图 + 真实交互（打开 index.html 确认可玩）；交付声明必须与验证结果一致。

### Q3 TODO 质量门（run_home/AGENTS.md）

**现状**：TODO.md 全部 `[x]` 但游戏实际不可玩。

**方案**：明确"未通过验证的条目不得标 `[x]`；验证失败标 `[~]` 并记录失败原因"。

### Q4 fixer 任务拆分强化（run_home/skills/work-plan/SKILL.md）

**现状**：skill 自述"复杂模块应拆分"但无强制规则，Wave 0 单 fixer 承担 game.js+engine.js 两个核心文件（16.5 min 串行）。

**方案**：强化为强制规则——预估实现 >5 min 的模块必须拆分；每个 fixer 任务 ≤2 个文件；核心逻辑模块（引擎/渲染/测试 harness）必须拆分为子任务。

### T1 测试运行方式规范（run_home/AGENTS.md + work-plan skill）

**现状**：主 agent 用 `sleep 12s` + 截图 + 像素分析验证测试页。

**方案**：明确测试验证统一走 `get_test_results`（P1 修复后可用）；禁止对测试页做像素采样分析；测试页保留 2s 兜底上报（test.js 的 report() 已幂等）。

## 4. 技术选型与备选方案

| 决策点 | 选择 | 备选 | 理由 |
|---|---|---|---|
| P1 修复位置 | 前端逐段编码 | 后端接受 %2F | 前端改动小、风险低、可立即验证 |
| P4 摘要化 | 不做 LLM 摘要 | 中段结构化压缩 | 摘要引入额外 LLM 延迟/成本，质量不可控；先解决截断过小这一确定性问题 |
| P2 缓存控制 | 依赖百炼隐式缓存 + enable_thinking 透传 | 显式 cache_control（仅 v3.2 支持且将下架） | 隐式缓存自动生效零成本；显式缓存收益低 |
| Q1 验证放宽 | 语法级静态检查 | 完全放开验证 | 平衡质量与子代理速度 |

## 5. 风险评估

| 风险 | 等级 | 缓解 |
|---|---|---|
| P1 修复后 axum 对未编码斜杠仍有问题 | 中 | 修复后立即实测两种 URL；若后端仍有问题则后端加解码兼容 |
| P2 enable_thinking 参数被不支持的服务端忽略 | 低 | 参数仅透传，不改变默认行为 |
| P3 新增 trait 方法影响其他 SessionStore 实现 | 低 | 提供默认实现或同步更新所有实现（Sqlite/内存） |
| P4 提高截断增加单轮输入 token | 低 | 8000 字符 ≈ 2K tokens，远小于全量重发代价；可配置回退 |
| Q1 放宽后子代理仍不检查 | 低 | 规则明确 + 主 agent 验收兜底 |
| 配置修改（run_home）不影响已运行会话 | 低 | 仅影响新会话 |

## 6. 影响范围

- **代码修改（Rust）**：`crates/visp-llm/src/openai.rs`、`crates/visp-core/src/agent_loop.rs`、`crates/visp-core/src/session.rs`、`crates/visp-db/src/store.rs`、`crates/visp-context/src/lib.rs`、`crates/visp-daemon/src/main.rs`
- **代码修改（前端）**：`visp-web/src/components/chat/GamePreviewDrawer.vue`
- **配置修改**：`visp-web/run_home/AGENTS.md`、`visp-web/run_home/skills/work-plan/SKILL.md`
- **不修改**：`crates/visp-tools/`（测试工具本身无 bug，是上游链路断裂）

## 7. 验收标准

1. `cargo test` 全绿、`cargo clippy -- -D warnings` 0 警告、`cargo fmt --check` 通过
2. 前端构建通过（visp-web 的 vite build / tsc）
3. 实测：预览 URL 两种形式均返回 200，`test/test.html` 渲染 + `get_test_results` 返回真实结果
4. 配置审查：run_home 四份文档修改符合设计
5. 回归：新会话中无 thinking-only 续轮（配置 enable_thinking=false 时）、无每轮全量读库日志