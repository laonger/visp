# Design 文档实现状态统计

> 生成日期：2026-11-12。对 `docs/design/` 下全部 58 个设计文档逐份对照代码核实（证据均为实际代码位置，非文档自述）。
> 分类口径：**完整实现** = 核心功能全部落地（允许架构演进/细节偏差）；**部分实现** = 主体落地但有明确缺口；**未实现** = 无实质代码落地。

## 一、总体统计

| 状态 | 数量 | 占比 |
|---|---|---|
| 完整实现 | 33 | 56.9% |
| 部分实现 | 21 | 36.2% |
| 未实现 | 3 | 5.2% |
| 总纲（非逐项验收） | 1 | 1.7% |
| **合计** | **58** | |

## 二、完整实现（33）

| 文档 | 备注 |
|---|---|
| 2026-06-04-visp-design-phase1.md | 核心抽象 + proto 全 RPC 落地 |
| 2026-06-04-visp-design-phase2.md | LLM Provider + 内置工具落地（OpenAI 提前实现） |
| 2026-06-04-visp-design-phase3.md | Agent 核心 + Daemon（热重载/软上限等被后续设计演进取代） |
| 2026-06-04-visp-design-phase5.md | CodeGraph（较设计扩展 7 种语言 + trace/impact） |
| 2026-06-04-visp-design-cancel-proto.md | Cancel 协议落地，spawn 模型演进为常驻 orchestrator |
| 2026-06-05-visp-design-block-abstraction.md | Block 抽象 v3（theme.rs/ui.rs），样式常量有扩展 |
| 2026-06-05-visp-design-render-cache.md | 渲染缓存落地；`render_chat_area` 仍有 O(N²) 残留（`ui.rs:747,841`） |
| 2026-06-05-visp-design-tui.md | TUI 总设计落地（多标签/图片被后续设计推翻，属演进） |
| 2026-07-27-ui.md | 总界面设计全部落地（状态栏/折叠/拖拽/tab） |
| 2026-06-18-visp-design-cli-tabs.md | Tab 体系落地（分页固定 4/页，非按宽度动态） |
| 2026-06-20-visp-design-resume-subagent-tabs.md | 子 agent tab 回放落地（截断策略与文档略异） |
| 2026-06-07-visp-design-codegraph-tools.md | 3 个基础 codegraph 工具落地 |
| 2026-06-12-visp-design-soft-loop-limit.md | soft/hard limit + doom loop 检测落地 |
| 2026-06-18-visp-design-cancel-cascade-fix.md | 三处取消级联修复全部落地 |
| 2026-06-09-visp-design-user-query-selection.md | 选择式确认栏落地（竖排而非横排，UI 偏差） |
| 2026-06-10-visp-design-context-management.md | Context 管理总纲落地 |
| 2026-06-10-visp-design-context-management-phase2.md | visp-context 独立 crate 落地 |
| 2026-06-13-visp-design-persistence.md | SQLite 持久化落地（会话 ID 无 `ses_` 前缀） |
| 2026-06-10-visp-design-launcher.md | launcher 落地（crate 名 `vbw` → `visp`） |
| 2026-08-07-visp-config.md | visp-config crate 全 API 落地 |
| 2026-08-07-visp-config-persist.md | save_config 原子写 + 7 个测试落地 |
| 2026-06-23-visp-design-self-observability.md | Wave 0–2 全落地（Wave 3 为文档显式暂缓项） |
| 2026-08-15-log-level-separation-design.md | 日志/OTLP level 分离落地 |
| 2026-09-16-notification.md | 终端通知（OSC99/777/9/BEL + 节流）落地 |
| 2026-06-09-visp-design-prompt-optimization.md | System prompt 动态注入落地 |
| 2026-06-14-model-field-bug-analysis.md | bug 分析文档，问题已修复（`config.rs:1375`） |
| 2026-08-03-llm-400-truncated-toolcall-fix-design.md | bug 修复落地（openai/anthropic 双侧防御） |
| 2026-08-03-visp-design-image-generation.md | 文生图落地（openai + aliyun） |
| 2026-08-03-visp-design-llm-image-output.md | LLM 图片输出落地（缓存目录/哈希算法有偏差） |
| 2026-08-03-visp-design-vision-image-input.md | vision 输入落地（base64 实际已持久化，与设计相反） |
| 2026-09-24-reload-design.md | /reload + filewatcher + TUI 自动重连全落地 |
| 2026-09-25-fs-watcher-and-agents-bound-design.md | visp-fs crate + AGENTS.md 向上边界落地 |
| 2026-09-29-thinking-delta-and-double-loop-design.md | ThinkingDelta 增量 + 双 loop 防护落地 |

## 三、部分实现（21）

| 文档 | 已落地 | 缺口 |
|---|---|---|
| 2026-06-04-visp-design-phase4.md | TUI 前端核心（REPL 方案被 TUI 取代） | `/quit`、`-c/--config`、双 Ctrl+C 退出未实现 |
| 2026-06-15-visp-design-multi-agent.md | 多 agent 运行时骨架（registry/loader/orchestrator/tab） | ① **权限规则未接入执行路径**：`check_permission` 无生产调用点，deny/allow 不生效；② **allowed_sub_agents 半闭环**：文件加载器不解析该字段（`agent_loader.rs:246` 恒空），内建 subagent 全为空列表，嵌套委派实际不可用；③ `_inbox_rx` 被丢弃（`orchestrator.rs:547,820`），spawn 前置错误只能等 1800s 超时；④ task_id 复用、`/agent` 命令、/list 层级展示未实现 |
| 2026-06-07-visp-design-init.md | /init 基础流程 | 无 `--force`；不建 `.visp/plans/`；无 CodeGraph 同步建图（改懒加载）；无 StatusUpdate；`skip_context` 未标记 |
| 2026-06-08-visp-design-webfetch.md | WebFetch 主体（超时/大小/MIME/HTML→MD） | **项目级白名单不参与审批判定**（`fetch.rs:167-183` 只查 daemon 白名单），`.visp/webfetch.toml` 命中域名仍弹审批 |
| 2026-06-09-visp-design-mcp.md | visp-mcp crate 全链路（stdio/HTTP + manager） | 断线为 30s 轮询非退出回调；断线不摘除旧工具，重连空列表时工具永久残留 |
| 2026-07-13-visp-design-agent-tools.md | AgentTool + per-agent 工具注册 | 工具特有参数（files/query 等）未实现；无 `agent_spawn.<name>` span；`PendingSpawn` 死代码残留 |
| 2026-06-09-visp-design-ctrl-c-cancel.md | TUI/agent loop 层取消强化 | daemon 侧 Cancel 未按 session 清理 `pending_queries`（`service.rs:758-765` 仅转发） |
| 2026-06-18-visp-design-parallel-subagent-observability.md | INFO 日志 + panic 兜底（catch_unwind→父 agent 收错误） | 文档要求的 2 个并行集成测试不存在 |
| 2026-08-15-subagent-concurrency-design.md | 并发限制 + FIFO 队列（含测试） | **父 agent 取消后 `queued_spawns` 不清理**，排队请求仍会被 spawn（`orchestrator.rs:1253-1265`） |
| 2026-06-10-visp-design-context-management-phase1.md | Token 估算 + 裁剪调用链 | 无按模型名内置 context_window 对照表（统一 fallback 128k）；顶层 `[llm] max_context_tokens` 写法已不生效 |
| 2026-06-13-visp-design-session-resume.md | `-s` 恢复 + 前缀匹配 | launcher `visp --list` 不可用（仅 visp-tui 有 `--list`）；多匹配返回 `invalid_argument` 非文档的 `NotFound`；`/sessions` 命令未实现 |
| 2026-06-12-visp-design-codegraph-highlevel-tools.md | Context/Trace/Impact 三工具 | `detail="full"` 只输出 ±8 行窗口；`related` 判定恒真（`codegraph.rs:357`）；trace 无每跳源码；不支持限定名；无 50 跳上限 |
| 2026-06-13-visp-design-codegraph-search.md | FTS5+BM25+评分排序（Phase 1 完成） | Phase 2 全未做：`kind:/lang:/path:` 查询语法、Levenshtein 模糊匹配；Go `field_declaration` 解析缺失 |
| 2026-06-17-visp-design-refactor-agent-loop.md | 5 个子函数已提取 | `run_agent_loop` 仍 491 行（目标 ~100）；USER_QUERY 等待逻辑仍内联 |
| 2026-06-12-visp-design-tool-display.md | 4 类工具定制渲染 | 结果摘要/图标仅覆盖 4/19 个工具（grep/glob/task/skill/codegraph_* 均空）；`tool_display.rs` 未拆分；`tc_display()` 死代码 |
| 2026-08-02-visp-design-multimodal-cli-image.md | 图片缓存/渲染/标记解析全链路 | `read_file` 读图分支被 vision 工具方案替代（文档验收项不成立）；路径空格 `%20` 编码未实现 |
| 2026-07-01-visp-design-langfuse-otel-compatibility.md | P0 全部 + P1 部分 | **tool arguments 无条件上报**（`agent_loop.rs:1418-1422`），与"默认不上传"设计相反；`capture_tool_args/results` 配置缺失；metadata 为单 blob 非独立 attribute |
| 2026-07-08-visp-design-prompt-content-optimization.md | 五段式 system prompt 重构 | §9.1 后续项未落地：Result Contract 未注入子 agent |
| 2026-09-27-herdr-integration-design.md | 仅外置 hook 脚本形态（`assets/hooks/herdr.hook.sh`） | 原设计主体（TUI 内 reporting、`[herdr]` 配置、自动续接、token 上报）未实现 |
| 2026-09-27-visp-hooks-design.md | hook 一期完整（13 事件 + dispatcher + 运行时） | 阶段 2b 受控 Pre 介入未实现；`SessionEnd` 为 daemon 级；Windows 未验证 |
| 2026-09-28-visp-design-acp.md | M1 完整（agent.rs/translate/approval/supervisor） | M2（session/load、图片、usage_update、斜杠命令）、M3 全未做 |

## 四、未实现（3）

| 文档 | 代码现状 |
|---|---|
| 2026-09-18-visp-design-copy-provenance.md | 复制链路仍为原文网格（`selection.rs:198`）；全仓无 provenance/RowOrigin/SourceRef 符号。仅前置条件 BlockRows（`app.rs:332`）存在 |
| 2026-10-05-tool-call-token-efficiency-design.md | P0/P1/P2 全无痕迹：指南未瘦身、skill 无预算、truncate 仍 100KB 弃尾、无 per-tool 观测 |
| 2026-07-31-visp-design-container.md | 全仓无 ContainerExecutor/visp-container/docker 相关代码；tools 仍直接 `std::fs::`/`Command::new` |

## 五、总纲（1）

| 文档 | 说明 |
|---|---|
| 2026-06-04-visp-design.md | 总设计文档，9 大模块均已落地；无逐条验收项，不计入三分类 |

## 六、高优先级缺口汇总（建议跟进）

按影响排序，均为核实过程中发现的实际缺陷（非仅"文档未做完"）：

1. **多 agent 权限规则不生效**：`check_permission`（`agent_definition.rs:99-137`）已实现且有单测，但生产代码从未调用，子 agent 的只读/禁写约束形同虚设。
2. **allowed_sub_agents 半闭环**：文件定义无法声明该字段、内建 subagent 全为空列表 → 嵌套委派实际不可用。
3. **spawn 前置错误无法回传**：`_inbox_rx` 被丢弃（`orchestrator.rs:547,820`），max-depth/未知 agent 错误导致父 AgentTool 阻塞至 1800s 超时。
4. **WebFetch 项目级白名单不参与审批**：`.visp/webfetch.toml` 命中域名仍弹审批（`fetch.rs:167-183`）。
5. **父 agent 取消后排队 spawn 仍执行**（`orchestrator.rs` drain 未校验父状态）。
6. **Langfuse tool arguments 无条件上报**（`agent_loop.rs:1418-1422`），违背默认安全设计。
7. **MCP 断线旧工具永久残留**：重连拿到空工具列表时跳过清理（`manager.rs:138-140`）。
8. **daemon Cancel 不清理 `pending_queries`**（`service.rs:758-765`）。
9. **tool-display 结果摘要仅覆盖 4/19 工具**；`codegraph_context detail="full"` 只输出 ±8 行窗口。
10. **CodeGraph Phase 2**（查询语法/模糊匹配）与 **token 效率优化（2026-10-05）**、**copy-provenance（2026-09-18）**、**容器支持（2026-07-31）** 为三大未启动方向。
