# 工作计划：代码审查修复（ae456e6..HEAD 全量审查问题处置）

- 日期：2026-12-14
- 状态：待批准
- 输入：`docs/design/2026-12-13-review-remediation-design.md`（已定稿，28 条全部拍板）
- 范围：P0×4 + P1×12 + P2×8，共 28 项，约 20 个 commit，3 个 Wave
- 约束：不执行任何 push；本计划与设计文档保持未跟踪、不提交；每步过 `cargo build --workspace && cargo clippy --workspace -- -D warnings && cargo fmt -- --check` 后再跑对应包测试

## 概述

按设计文档 §3 的 5 个修复批次组织为 3 个 Wave：

- **Wave 1**（3 条并行 lane）：剪裁子系统（P0-1/2/4 + P1-5）、并发隔离（P0-3）、config 校验层（P1-7~11 + P2-19/20/21）。
- **Wave 2**（2 条并行 lane）：TUI/落库回放一致性（P1-12~17 + P2-23~26，含 proto 变更）、in-turn target_tokens 口径（P1-6）。
- **Wave 3**（1 条 lane）：模板解析统一（P1-18 + P2-22）+ 全 workspace 终检。

串行原因：TUI 批与剪裁批都改 `visp-daemon/src/service.rs`；模板批与 P0-3 都改 `main.rs`/`turn_start_hook.rs`。

---

## Wave 1

### Lane A：剪裁子系统（visp-context + visp-core，4 个 commit 串行）

#### A1：P0-4 快路径补 8000 字符截断
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | fast_path_truncates_oversized_tool_output | 预算充足时超长工具输出仍被截断到 8000 字符 + 尾注 |
| 2 | fast_path_anchors_truncated_tokens | 截断后锚点按截断后实际 token 计入，非原文口径 |
| 3 | slow_path_behavior_unchanged | 回归：慢路径截断行为不变 |

##### 🟢 绿 — 实现
把「超长 Tool 消息 → 8000 字符截断 + 提示尾注」从 `DefaultContextTrimmer`/fallback 抽成独立函数，`trim()` 快慢路径共用（先截断、再判预算）；截断常量复用 `visp-tools/src/truncate.rs`，不新增第三处定义。位置：`crates/visp-context/src/trimmer.rs:100-103`。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context && cargo build --workspace && cargo clippy --workspace -- -D warnings`

##### 📦 提交
`fix(context): fast path applies 8000-char tool output truncation (P0-4)`

#### A2：P1-5 回收量口径统一
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | reclaimed_tokens_use_for_prompt_estimate | 被剪条目回收量按 `for_prompt` 口径估算 |
| 2 | trim_budget_converges | 剪裁后账本不再高估回收，不反复触发剪裁 |

##### 🟢 绿 — 实现
`crates/visp-context/src/engine.rs:129` 回收量从 `estimate_message_tokens` 改为与 deficit 相同的 `for_prompt` 估算口径。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context`

##### 📦 提交
`fix(context): reclaim estimate uses for_prompt accounting (P1-5)`

#### A3：P0-1 剪裁结果落回 history 原件
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | pruned_content_persists_across_requests | 剪裁后下一轮请求仍见占位符，原文不回归 |
| 2 | terminal_pruned_entries_not_reselected | `mark_pruned` 终态条目不再被策略重选 |
| 3 | summary_reads_original | 摘要输入仍读原件（设计拍板：摘要读原件） |
| 4 | usage_anchor_matches_persisted_view | 锚点口径与持久化后视图一致 |

##### 🟢 绿 — 实现
剪裁结果写回 history 原件（占位符替换持久化），替代「副本上替换、下轮丢弃」；`strategies.rs:77,101,125` 终态策略配套调整。实现前先在 lane 内定稿「剪裁持久化」的具体回写点（trim 时写回 vs 提交时写回）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context && cargo test -p visp-daemon`

##### 📦 提交
`fix(context): persist pruning results into history (P0-1)`

#### A4：P0-2 ContextIndex 按 session 隔离
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | entries_isolated_between_sessions | 两个 session 同 EntryId/message_id 不互相污染 |
| 2 | stale_entries_not_visible_cross_session | session A 的过期条目不影响 session B 剪裁决策 |

##### 🟢 绿 — 实现
`pruning_assembly.rs:43-45` 的单 `Arc<ContextIndex>` 改为按 session 维度存取（`service.rs:1526` 注入点配套：per-session map 或 session-scoped 构造）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-context && cargo test -p visp-daemon`

##### 📦 提交
`fix(context): scope ContextIndex per session (P0-2)`

### Lane B：并发隔离（P0-3，1 个 commit）

#### B1：InTurnEchoSlot 按 session 维度存取
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | echo_slots_isolated_between_sessions | 并发两回合各自回显，互不覆盖/串流 |
| 2 | slot_cleaned_after_turn | 回合结束槽位清理，无泄漏 |

##### 🟢 绿 — 实现
`main.rs:618` 的全局单槽位改为 per-session 存取（会话上下文携带或 session-keyed map）；`turn_start_hook.rs:125` 写入点与 echo 消费点配套。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo test -p visp-core`

##### 📦 提交
`fix(daemon): scope in-turn echo slot per session (P0-3)`

### Lane C：config 校验层（visp-config + visp-core，6 个 commit 串行）

#### C1：P1-8 CLI 指定配置走统一校验管线
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | explicit_config_runs_full_validation | `--config` 非法 compaction 配置与默认路径行为一致（报错/clamp/warning） |

##### 🟢 绿 — 实现
`config.rs:1427-1431` 早退分支只负责加载，校验/clamp 从默认路径尾部抽成独立函数，两个入口共用。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config`

##### 📦 提交
`fix(config): unified validation pipeline for explicit --config (P1-8)`

#### C2：P1-7 项目级 `[compaction.in_turn]` 合并
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | project_level_in_turn_disable_works | 项目级 `enabled=false` 真正关闭 in-turn |
| 2 | project_fields_merge_individually | 项目级写字段逐个覆盖，未写字段继承全局 |

##### 🟢 绿 — 实现
`CompactionOverrides` 加 `in_turn: Option<InTurnOverrides>`，逐字段合并（`config.rs:702-729`）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config`

##### 📦 提交
`fix(config): project-level [compaction.in_turn] overrides (P1-7)`

#### C3：P1-9 + P1-10 + P2-20 校验与 clamp
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | max_per_turn_zero_means_disabled_with_warning | `max_per_turn=0` 合法（关闭意图）+ warning 提示用 `enabled=false` |
| 2 | in_turn_numeric_fields_clamped | `max_summary_tokens=0`、`keep_recent_iterations=usize::MAX`、`failure_cooldown_iterations` 极大值 clamp 回默认 + warning |
| 3 | target_ratio_must_be_below_trigger_ratio | `target_ratio >= trigger_ratio` 且 `enabled=true` 时拒绝启动，错误信息说明两线关系 |
| 4 | ratio_check_skipped_when_disabled | `enabled=false` 时不因 ratio 矛盾拒绝启动 |
| 5 | top_level_fields_clamped_to_upper_bound | 顶层 `keep_recent_turns`/`max_summary_tokens` 极大值 clamp 到上界 + warning |

##### 🟢 绿 — 实现
`config.rs:1112-1118` in-turn 字段校验（方案 C：语义分开）；`target_ratio < trigger_ratio` 硬校验仅 `enabled=true` 时执行；`config.rs:1144-1176` 顶层 clamp 补上界（in-turn 字段归本条，不与 P2-20 重复定义）。`docs/daemon.example.toml` 补两线关系注释。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config`

##### 📦 提交
`fix(config): in-turn field validation, ratio cross-check, upper clamps (P1-9,P1-10,P2-20)`

#### C4：P1-11 模板加载校验口径统一
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | messages_placeholder_must_be_in_user_section | `{messages}` 只在 system 段时加载报错，错误信息含「user 段」 |
| 2 | valid_template_loads_unchanged | 合法模板加载行为不变 |

##### 🟢 绿 — 实现
`summary_template.rs:95-98` 加载校验先 `split_sections`，`{messages}` 在 user 段校验，其余占位符维持整份校验；渲染器（visp-context）不动。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-config && cargo test -p visp-context`

##### 📦 提交
`fix(config): validate {messages} placement at template load (P1-11)`

#### C5：P2-19 删除 config 层死渲染代码
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | （编译级验证） | 无残留引用，workspace 编译零 warning |

##### 🟢 绿 — 实现
删 `summary_template.rs:140-211` 的 `render`/`fill_placeholders` 及其测试；`DEFAULT_SUMMARY_TEMPLATE`/版本标签/`REQUIRED_PLACEHOLDERS`/`load` 全保留。**依赖 C4（同文件，先后串行）**。

##### 🧪 测试 → 🔍 类型检查
`cargo build --workspace && cargo clippy --workspace -- -D warnings`

##### 📦 提交
`chore(config): remove dead render functions from summary_template (P2-19)`

#### C6：P2-21 core InTurnPolicy 默认值对齐
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | core_default_policy_is_enabled | `InTurnPolicy::default()` 为 `enabled: true` |
| 2 | trigger_short_circuits_without_compactor | 无 compactor 时触发判定安全空转不报错（`agent_loop.rs:506` 路径） |

##### 🟢 绿 — 实现
`visp-core/src/compaction.rs:79-88` `Default` 改 `enabled: true`；`from_section` 保持生产构造唯一入口；doc comment 标注「Default 反映产品缺省、无执行器时安全空转」。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core`

##### 📦 提交
`fix(core): InTurnPolicy default enabled, from_section stays canonical (P2-21)`

---

## Wave 2

### Lane D：TUI/落库回放一致性（proto + tui + daemon + db，9 个 commit 串行）

#### D1：P1-12 proto `kind` 字段（本 lane 其余步骤的基础）
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | zero_option_question_renders_as_question | 零选项自由提问实时渲染问题块，非审批卡片 |
| 2 | replay_without_kind_does_not_panic | 旧库回放（无 `kind`）不 panic |

##### 🟢 绿 — 实现
proto `UserQuery`/`UserQueryNotice` 与 `UserQueryInfo` 加 `kind`（`approval|question`），组装侧显式赋值；`UserQueryInfo` 加 `#[serde(default)] kind` 兼容旧库。改 `.proto` 后重新编译即可，不手改生成代码。

##### 🧪 测试 → 🔍 类型检查
`cargo build --workspace && cargo test -p visp-tui && cargo test -p visp-daemon`

##### 📦 提交
`feat(proto): add kind field to user query messages (P1-12)`

#### D2：P2-23 approval 表 UNIQUE + upsert（db 层独立，可与 D1 并行但同 lane 串行）
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | duplicate_approval_upserts_single_row | 同 (session_id, tool_call_id) 重复落库表内仅一条且为最新状态 |
| 2 | migration_collapses_existing_duplicates | 迁移清理存量重复行（每组保留最新一条）后建索引成功 |

##### 🟢 绿 — 实现
`approval_repo.rs:18-31` schema 建 `UNIQUE(session_id, tool_call_id)`；落库改 `INSERT ... ON CONFLICT DO UPDATE`（后写覆盖，语义与现状一致）；迁移先清重再建索引。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo test -p visp-daemon`

##### 📦 提交
`fix(db): unique constraint + upsert for approvals (P2-23)`

#### D3：P1-13 实时/回放单一事实源
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | live_echo_matches_replay_text | 同一审批实时回显与回放块文本一致（含 detail/tool_name） |
| 2 | subagent_approval_routes_to_correct_session | 子 agent 审批回显路由到正确 session |

##### 🟢 绿 — 实现
实时复用 `approval_block_text`，`ConfirmState` 保存 session_id，回显按 session 路由；实时与回放从同一份落库 `UserQueryInfo` 构造（`event.rs:75-108`、`app.rs:1240-1246,1895-1908`）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-tui`

##### 📦 提交
`fix(tui): single source of truth for approval echo/replay (P1-13)`

#### D4：P1-14 Ctrl+C 中断审计与回显
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | interrupt_audited_as_interrupted_not_deny | Ctrl+C 中断后审计记录 `interrupted` 而非 Deny |
| 2 | replay_renders_interrupted_notice | 回放渲染「因中断未响应」而非审批拒绝块 |

##### 🟢 绿 — 实现
TUI 回显「已中断（未响应审批）」（`event.rs:791-796`）；审计来源标注 `timeout_or_cancel` → 独立 `interrupted` 类别（`agent_loop.rs:1848-1852,1103-1108`）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core && cargo test -p visp-tui`

##### 📦 提交
`fix(core,tui): audit interrupts as interrupted, echo honestly (P1-14)`

#### D5：P2-25 Esc 回显按 kind 区分（依赖 D1 的 kind 字段）
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | single_option_question_esc_echoes_cancel | 单选项提问 Esc 回显 Cancel 且落库非空 |
| 2 | approval_esc_still_denies | 审批 Esc 仍为 Deny |

##### 🟢 绿 — 实现
`confirm_reply_echo`（`event.rs:79-86,888-892`）越界索引仅 `options.is_empty()` 时回落审批标签；非审批 kind 的 Esc 构造 Cancel 回显，daemon 落库对应文本。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-tui && cargo test -p visp-daemon`

##### 📦 提交
`fix(tui): esc echo distinguishes deny vs cancel by kind (P2-25)`

#### D6：P1-15 skip_context 过滤 + P2-24 空 Other 视作取消
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | last_user_message_excludes_skip_context | `/compact` 后 `input_history` 上箭头翻到用户最后一句话而非摘要 prompt |
| 2 | user_inputs_exclude_skip_context_and_empty | `user_inputs` 过滤 `skip_context` 与空内容 |
| 3 | blank_other_answer_cancels_query | 空/纯空白 Other 回答不产生 User 消息落库，提问转取消态 |
| 4 | non_blank_other_unaffected | 非空白回答不受影响 |

##### 🟢 绿 — 实现
`message_repo.rs:239-253` 查询加 `AND skip_context = 0`（`user_inputs` 同步过滤）；`event.rs:857-863` 空 Other 不 `send_response`，daemon 入口拦截视作取消（服务端收口，所有前端受益）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo test -p visp-daemon && cargo test -p visp-tui`

##### 📦 提交
`fix(db,daemon): filter skip_context queries, blank Other cancels (P1-15,P2-24)`

#### D7：P1-16 空 assistant 载体消息
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | empty_assistant_with_query_persists | agent 无正文直接提问时重连回放能看到问题块 |
| 2 | plain_empty_assistant_still_skipped | 无 UserQuery 的空正文仍不提交（回归） |

##### 🟢 绿 — 实现
`agent_loop.rs:1259-1275`：`clean_text` 为空但带 UserQuery 时仍提交空正文 assistant 消息（例外条件：有 UserQuery 时空正文也提交）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core`

##### 📦 提交
`fix(core): persist empty assistant carrier for user queries (P1-16)`

#### D8：P1-17 断线 pending 提问重连可交互（依赖 D1/D3）
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | pending_query_interactive_after_reconnect | 断线期间产生的提问，重连后可作答且 agent 收到回答继续执行 |
| 2 | answered_queries_replay_readonly | 已回答项回放仍为只读 |
| 3 | pending_approval_restores_confirm | 审批同理恢复 confirm 状态 |

##### 🟢 绿 — 实现
daemon 在 `JoinSession` 时对 pending_queries 重发实时 `UserQuery`（带 kind/query_id），复用实时通道（设计拍板倾向方案）；TUI 重建可交互块与实时路径同源（复用 D3 单一事实源）。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo test -p visp-tui`

##### 📦 提交
`fix(daemon,tui): replay pending queries as interactive (P1-17)`

#### D9：P2-26 回放审批块按 tool_call_id 定位（依赖 D3）
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | orphan_approval_inserted_after_tool_call | 审批后工具被取消（无 ToolResult）时回放块紧随对应 ToolCall |
| 2 | unmatched_tool_call_id_falls_back_to_append | tool_call_id 无匹配时回落 append，顺序稳定 |

##### 🟢 绿 — 实现
`app.rs:802-810` 回放时按 `tool_call_id` 找到已渲染 ToolCall/AgentCall 插入其后（工具调用之后、ToolResult 之前）；无 schema 变更。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-tui && cargo test -p visp-daemon`

##### 📦 提交
`fix(tui): replay approval blocks anchored by tool_call_id (P2-26)`

### Lane E：in-turn target_tokens 口径（P1-6，1 个 commit）

#### E1：target_tokens 计算口径修正
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | target_tokens_capped_by_deficit | `target_tokens = min(max_summary_tokens, segment_tokens − deficit)`，deficit 大于段长时不产生放大目标 |
| 2 | target_tokens_floors_reasonably | 结果有合理下限，不生成空/负目标 |

##### 🟢 绿 — 实现
`in_turn_compactor.rs:63-77`（daemon）与 core 侧计算同步改口径，与账本（Lane A 的 for_prompt 口径）一致。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core && cargo test -p visp-daemon`

##### 📦 提交
`fix(core,daemon): in-turn target_tokens accounting aligned with ledger (P1-6)`

---

## Wave 3

### Lane F：模板解析统一（P1-18 + P2-22，2 个 commit）

#### F1：P1-18 模板路径统一按项目根解析
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | in_turn_template_resolves_from_project_root | daemon 从非项目目录启动时，in-turn 加载项目根下的自定义模板而非静默回退 |
| 2 | three_entrypoints_share_resolver | 手动压缩 / turn-start / in-turn 三入口走同一 helper |

##### 🟢 绿 — 实现
config 层定义「相对项目根」解析 helper；in-turn 执行器按 `session.project_path` 解析（`main.rs:116-121`），turn-start 按 `working_dir` 归一到项目根。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon && cargo test -p visp-config`

##### 📦 提交
`fix(daemon): resolve summary template from project root everywhere (P1-18)`

#### F2：P2-22 模板按会话解析并缓存
##### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | template_loaded_once_per_session | 多回合仅首次加载读盘 |
| 2 | broken_template_warns_once | 模板损坏时 warning 只出现一次 |

##### 🟢 绿 — 实现
模板按会话解析并缓存（解析基准遵循 F1 的项目根），会话内首回合加载后复用；**不用进程级单份缓存**（多项目 daemon 下与项目根解析矛盾，见设计 P2-22 讨论结果）。运行中改模板需重开会话生效。

##### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon`

##### 📦 提交
`fix(daemon): cache summary template per session (P2-22)`

### 终检（全 workspace 门禁）

```
cargo build --workspace
cargo clippy --workspace -- -D warnings
cargo fmt -- --check
cargo test --workspace
```

已知偶发失败 `filewatch_integration::missing_dir_is_remounted_and_rescanned`（计时敏感）单独重跑确认。

---

## Wave 并行策略

### Wave 1（3 条并行 lane，lane 内串行）
- Lane A（剪裁子系统）: A1 → A2 → A3 → A4
- Lane B（并发隔离）: B1
- Lane C（config 校验层）: C1 → C2 → C3 → C4 → C5 → C6

### Wave 2（2 条并行 lane，lane 内串行）
- Lane D（TUI/回放一致性）: D1 → D2 → D3 → D4 → D5 → D6 → D7 → D8 → D9
- Lane E（in-turn 口径）: E1

### Wave 3（1 条 lane）
- Lane F（模板解析）: F1 → F2 → 终检

## 依赖关系总览

```
Wave 1   Lane A (剪裁) ──┐
         Lane B (P0-3) ──┼──► Wave 2   Lane D (TUI/回放) ──┐
         Lane C (config)─┘            Lane E (P1-6) ──────┼──► Wave 3  Lane F (模板) ──► 终检
                                        ▲                    │
                                        └── 依赖 Lane A 口径 ─┘
批内依赖：C5 依赖 C4（同文件）；D5 依赖 D1（kind 字段）；D8 依赖 D1/D3；D9 依赖 D3；F2 依赖 F1
跨 lane 依赖：E1 依赖 Lane A 的 for_prompt 口径定稿；Lane D 与 Lane A 都碰 service.rs 故分 Wave
```

## 测试覆盖汇总

| Wave | Lane | 模块/包 | 步骤 | 测试用例数 |
|---|---|---|---|---|
| 1 | A | visp-context, visp-daemon | A1-A4 | 10 |
| 1 | B | visp-daemon, visp-core | B1 | 2 |
| 1 | C | visp-config, visp-core | C1-C6 | 12 |
| 2 | D | visp-tui, visp-daemon, visp-db, visp-core | D1-D9 | 18 |
| 2 | E | visp-core, visp-daemon | E1 | 2 |
| 3 | F | visp-daemon, visp-config | F1-F2 | 4 |

## 备注

- **protoc 必装**：`crates/visp-proto` build.rs 依赖，D1 改 proto 前确认环境。
- **proto 变更**：只改 `.proto` 重新编译，生成代码在 `target/` 自动刷新，不手改。
- **不 push**：远端 `game/tokens` 保持 `3a18c72` 不动；设计/计划文档不入库。
- **截断常量唯一来源**：A1 复用 `visp-tools/src/truncate.rs`，禁止第三处定义。
- **P2-23 迁移顺序**：先清存量重复行再建 UNIQUE 索引，迁移需幂等。
- **已知偶发失败**：`filewatch_integration::missing_dir_is_remounted_and_rescanned` 计时敏感，与本次改动无关，单独重跑确认即可。
- **有意不做**：mtime 模板热更新（P2-22 方案 B，放弃）；UserQuery 独立落表（P1-16 方案 B，放弃）；`{messages}` 任意段渲染（P1-11 方案 B，放弃）。
