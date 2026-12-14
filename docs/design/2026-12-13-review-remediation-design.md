# 代码审查修复设计：ae456e6..HEAD 全量审查问题处置

- 日期：2026-12-13
- 状态：**已定稿**（28 条全部拍板，本文档为修复实施的唯一依据；修复顺序见 §3）
- 范围：`git diff ae456e6..HEAD`（55 commits，约 23k 行）全量审查发现的问题
- 审查方式：5 路并行子代理审查（core / context / daemon / config+llm / db+tui）+ 主代理对 P0 逐条亲自核验

## 0. 使用约定

- 每个问题一节，含：**问题**（现象 + 代码证据）、**候选方案**、**讨论结果**。
- 讨论结果初始为「待讨论」；拍板后回填：选定方案、理由、放弃其他方案的原因。
- 全部讨论完毕后，本文档作为修复实施的唯一依据；修复顺序见 §3。

---

## P0（设计级错误，已亲自核验）

### P0-1 剪裁结果不跨请求持久，下一轮全量原文回归

**位置**：`crates/visp-context/src/trimmer.rs:63-95,100-103`、`crates/visp-context/src/index.rs:326-340`、`crates/visp-context/src/strategies.rs:77,101,125`、`crates/visp-core/src/prompt.rs:136`

**问题**：
1. `trim()` 每次在 history **副本**上做占位符替换，`mark_pruned` 只推进索引条目到终态 `Pruned`；
2. 三个剪裁策略只收集 `Stale/Superseded` 条目，`Pruned` 条目永不再选 → 占位符替换**不会在下一请求重放**；
3. agent_loop 的 history 原件从未被改动，下一轮 `prompt.rs:136` 又从原件全量拷贝 → 完整工具输出重新发给模型；
4. 同时 usage 锚点记的是上一轮**剪裁后**的小 prompt → 预算账面偏小，实际上下文持续膨胀，反复触发剪裁。

**候选方案**：

- **方案 A：落回 history 原件（持久替换）**。`trim()` 返回后把占位符写回 agent_loop 的 history 原件（替换消息内容，或置 `skip_context` + 占位符消息）。账实一致，锚点、DB、checkpoint 看到的都是剪裁后真实状态；`Pruned` 终态语义成立。代价：剪裁从「发送视图」变成「破坏性编辑」，需理清与 checkpoint 摘要的交互（建议摘要读原件）。
- **方案 B：每轮重放替换（保持现设计，补重放）**。`Pruned` 条目每轮 `trim()` 时重新应用占位符（索引记录占位符内容或重放时重新生成）。history 原件不动，checkpoint/摘要仍读全量。代价：索引需额外存占位符文本，「Pruned 终态」语义要改名改文档，本质是用重放模拟 A 的状态。

**讨论结果**：**选定方案 A**（用户拍板）。落回 history 原件做持久替换，摘要读**原件**（剪裁只影响发送视图，checkpoint 摘要质量不受损）。理由：剪裁成为真实状态而非每轮重算的视图，锚点/deficit 账本口径自然一致；符合「索引不持久化、rebuild 从 history 重建」的现有约定——rebuild 时从剪裁后的 history 重建即可自洽；方案 B 需索引为每个 Pruned 条目存占位符文本，与「索引轻量」设计意图相悖，本质是用重放模拟 A 的状态。方案 B 放弃。实施要点：`trim()` 需返回可回写原件的变更集（或直接在原件上操作）；DB 落库的工具输出不受影响（落库发生在工具执行完成时）。

---

### P0-2 ContextIndex 是 daemon 全局单例，无 session 维度

**位置**：`crates/visp-daemon/src/pruning_assembly.rs:43-45`、`crates/visp-daemon/src/service.rs:1526`、`crates/visp-context/src/index.rs:17`

**问题**：装配期创建一个 `ContextIndex`，以 `Arc` 注入 service 共享给所有会话；`EntryId`/`message_id` 都是裸 `u64`（message_id 来自各会话 agent_loop 独立计数器）。多会话并发时 `entries_for_message` / `mark_pruned` 跨会话命中他人条目，剪裁互相污染。

**候选方案**：

- **方案 A：索引按会话隔离**。索引生命周期跟随会话（会话创建时 `ContextIndex::new()`，会话结束丢弃），装配层从「单实例」改为「per-session 工厂」。
- **方案 B：索引键加 session 维度**。`EntryId`/`message_id` 复合 session id，保持全局单例。改动面更小但键复杂化，rebuild 逻辑也要跟着改。

**讨论结果**：**选定方案 A**（用户拍板）。索引生命周期跟随会话：会话创建时 `ContextIndex::new()`，会话结束丢弃；`ContextTrimmerAssembly` 从「单实例注入」改为「per-session 工厂」（`create()` 返回专属 trimmer）。理由：索引本就是会话私有状态（事件都来自该会话的 history），隔离是更自然的建模；消除 `Arc<PruningTrimmer>` 内部锁竞争；方案 B 是在错误的生命周期上打补丁（键复杂化、全局锁竞争依旧、会话结束后残留死条目需额外清理）。方案 B 放弃。实施要点：与 P0-1 联动——trimmer 改 per-session 后，「落回原件」的回写路径也按会话走，两者一起改。

---

### P0-3 InTurnEchoSlot 全局单例，跨会话互覆

**位置**：`crates/visp-daemon/src/main.rs:618`、`crates/visp-daemon/src/in_turn_compactor.rs:30-45`、`crates/visp-daemon/src/turn_start_hook.rs`

**问题**：main 只建一个 echo 槽位，所有会话回合共用。并发会话 A、B 同时进入回合时，B 的 `before_turn` 覆盖 A 的 echo → A 的回合内摘要流被推到 B 的连接（或反之）。

**候选方案**：

- **方案 A：槽位按 session 维度存**（`HashMap<SessionId, Arc<dyn CompactionEcho>>`，回合结束清理）。
- **方案 B：执行器调用时显式传入 echo**，去掉共享槽位（需改 trait 签名，钩子与执行器需重新解耦）。

**讨论结果**：**选定方案 B**（用户拍板）。echo 作为 `InTurnCompactor` trait 方法参数显式传递，删除共享槽位；回合结束 = 栈展开 = echo 自动 drop，panic/取消/正常退出统一由所有权兜底，零清理代码。理由：清理时机问题（异常路径下 `after_turn` 可能不执行）在方案 A 中只能靠 RAII guard + 会话关闭兜底两条路径缓解，且残留条目有「回合间隙迷路推送」窗口期；方案 B 结构上不存在该问题。改动面重新评估后与 A 相当：echo 本就每回合在 `turn_start_hook.rs:125` 用 `ctx.event_publisher` 现建，构造材料在 `AgentLoopContext` 中已有，只需 visp-core trait 签名加 echo 参数 + 调用点透传，无需大改 hook 与执行器解耦。方案 A 放弃。

---

### P0-4 剪裁开启时快路径不做工具输出截断

**位置**：`crates/visp-context/src/trimmer.rs:100-103`

**问题**：不超预算时 `trim()` 直接 `to_vec()` 返回，无 8000 字符截断（只有 `DefaultContextTrimmer` 截）；即使走剪裁路径，截断也只在 fallback 内。与仓库约束「工具输出默认在两处截断」冲突——单条 100KB+ 工具输出可原样进模型。

**候选方案**：

- **方案 A：快路径也过一遍工具输出截断**（对超长 Tool 消息应用与 DefaultTrimmer 相同的 8000 字符截断）。
- **方案 B：确认这是有意设计**（依赖工具层 truncate.rs 的 ≈100KB 截断兜底），在文档标注口径并关闭本问题。

**讨论结果**：**选定方案 A**（用户拍板）。把「超长 Tool 消息 → 8000 字符截断 + 提示尾注」从慢路径 fallback 抽成独立函数，`trim()` 快慢路径共用（先截断、再判预算）。理由：约束「上下文层每条工具输出 8000 字符」应处处成立，而快路径是常态路径（多数请求不超预算），剪裁开启时该约束在最常走的路径上失效；且未截断的大输出放大预算压力。附带决策：截断后的消息按**截断后的实际 token 数**计入预算（快路径返回视图即最终发送内容，锚点口径与之一致；顺带收紧快路径自身的锚点口径，与 P1-5（回收量口径）同属账本口径修复但相互独立）。方案 B 放弃。

---

## P1（高置信 bug）

### P1-5 回收量估算口径错误

**位置**：`crates/visp-context/src/engine.rs:129`

**问题**：回收量用 `estimate_message_tokens`（含非发送内容）而非 `for_prompt` 口径，高估回收 → 剪裁不足。

**候选方案**：

- **方案 A：统一改用与 deficit 相同的估算口径**——回收量对被剪条目按 `for_prompt` 估算。
- **方案 B：保留现口径 + 打折系数**——按经验比例折减回收量。

**讨论结果**：**选定方案 A**（用户拍板）。回收量对被剪条目按 `for_prompt` 口径估算，与 deficit 同口径。理由：账本所有数字必须同一口径——deficit 按 `for_prompt` 算而回收按整条消息算会高估回收，导致剪裁不足、反复触发；与 P0-1/P0-4 同属「账本口径」修复，一起实施。方案 B 放弃：引入魔法数字，口径依旧不统一。

### P1-6 in-turn target_tokens 口径

**位置**：`crates/visp-core/src/agent_loop.rs:502`（组装 `TurnSummaryRequest`）、`crates/visp-core/src/compaction/turn_cut.rs:28`（折叠目标）

**问题**：两个同名 `target_tokens` 撞名且口径脱节——折叠目标 = `available × trigger_ratio`（由 deficit 可推出「摘要长度 ≤ 回合段 − deficit 才能折叠达标」），但传给摘要模型的 `{target_tokens}` 提示直接填配置 `max_summary_tokens`（固定值），与折叠算术无关。因 `601111c` 已移除长度验证，该值纯为提示、不校验；配置不当（如调大）会导致折叠后仍超触发线、白折一次。

**候选方案**：

- **方案 A：维持现状**——`max_summary_tokens` 作为固定提示，折叠充分性靠配置合理性保证。
- **方案 B：`min(max_summary_tokens, 回合段 − deficit)`**——配置值仍作上界，折叠数学要求更紧时自动收紧。
- **方案 C：纯 deficit 推导**（`回合段 − deficit`，无配置上界）。

**讨论结果**：**选定方案 B**（用户拍板）。组装 `TurnSummaryRequest` 时计算 `target_tokens = min(max_summary_tokens, segment_tokens − deficit)`。理由：方案 B 让提示第一次有正确语义（「摘要不超过此长度则折叠保证有效」），同时保留配置上界与用户显式控制权。方案 A 的提示与折叠数学脱节，配置不当会静默失效；方案 C 在 deficit 极大时提示可能小到摘要质量崩坏，且丢失显式控制权。方案 A/C 放弃。

### P1-7 项目级 `[compaction.in_turn]` 被 serde 静默丢弃

**位置**：`crates/visp-config/src/config.rs:702-729`

**问题**：`CompactionOverrides` 无 `in_turn` 字段，项目配置无法关闭或调整 in-turn；配置缺省 `enabled=true`，用户写 `enabled=false` 仍会执行回合内摘要。

**候选方案**：

- **方案 A：`CompactionOverrides` 加 `in_turn: Option<InTurnOverrides>`，逐字段合并**（与现有 `[compaction]` 覆盖机制同构）。
- **方案 B：项目级整个 `[compaction.in_turn]` 段整体替换全局段**（未写字段回落 `InTurnSection::default()`）。

**讨论结果**：**选定方案 A**（用户拍板）。项目级 `in_turn` 各字段逐个覆盖全局值，与现有覆盖语义同构，用户心智一致；改动小（一个字段 + 一个合并分支）。方案 B 与 `[compaction]` 其他字段「逐字段合并」风格不一致，易踩「项目里写一半字段、其余被重置为默认」的坑。方案 B 放弃。验收：补测试证明项目级 `enabled=false` 能真正关闭 in-turn。

### P1-8 CLI 指定配置文件时绕过 compaction 校验与 clamp

**位置**：`crates/visp-config/src/config.rs:1427-1431`

**问题**：早退分支只做 hooks 降级与 wire 校验，`validate_and_warn_compaction` 不执行。

**候选方案**：

- **方案 A：合并路径**——`--config` 分支只负责加载，加载后汇入与默认发现路径相同的校验/clamp 管线（把校验/clamp 从默认路径尾部抽成独立函数，两个入口都调用）。
- **方案 B：早退分支内联复制一份校验调用**。

**讨论结果**：**选定方案 A**（用户拍板）。校验逻辑只留一份、入口可以多个——校验覆盖面应取决于「配置是什么」而非「配置从哪来」。方案 B 两份校验代码必然漂移，放弃。此改动同时为 config 批后续条目（P1-9/P1-11）打底。验收：补测试——同一非法配置走 `--config` 与默认路径行为一致。

### P1-9 in_turn 计数字段零校验零 clamp

**位置**：`crates/visp-config/src/config.rs:1112-1118`

**问题**：`max_per_turn=0` 静默关闭、`max_summary_tokens=0` 生成 "at most 0 tokens" 请求、`keep_recent_iterations=usize::MAX` 永不触发、`failure_cooldown_iterations` 极大值长期不再尝试。

**候选方案**：

- **方案 A：校验拒绝非法值**（与 `trigger_ratio ∈ (0,1)` 硬校验同风格）。
- **方案 B：clamp 回退默认值**（与顶层 compaction clamp 策略同风格）。
- **方案 C：按字段语义分开处理**——有「明确关闭」语义的字段允许 0 但 warning 提示改用 `enabled=false`；无合法语义的纯数值字段 clamp 回退默认。

**讨论结果**：**选定方案 C**（用户拍板）。具体：`max_per_turn = 0` 允许（视为关闭意图）但 warning 提示「请用 enabled=false」；`max_summary_tokens = 0`、`keep_recent_iterations = usize::MAX`、`failure_cooldown_iterations` 极大值均 clamp 回退默认值并 warning。理由：`max_per_turn = 0` 有真实「关闭」语义，硬拒绝会拦住合法意图；纯数值字段的病态值无合法语义，clamp 回退与顶层策略一致。方案 A/B 放弃。验收：补单测覆盖四类字段。

### P1-10 未校验 `target_ratio < in_turn.trigger_ratio`

**位置**：`crates/visp-config/src/config.rs:1101-1118`、`crates/visp-core/src/compaction/turn_cut.rs:28-30`

**问题**：in-turn 切割目标用顶层 `target_ratio`，触发线用 `in_turn.trigger_ratio`；两者关系未校验，合法配置下折叠到 target 后仍高于触发线 → 同回合反复折叠（受 max_per_turn 限制但浪费摘要调用）。

**候选方案**：

- **方案 A：硬性报错**——配置加载时校验 `target_ratio < in_turn.trigger_ratio`（严格小于），违反拒绝启动并说明两条线关系。
- **方案 B：clamp 修正**——矛盾时自动压线并 warning。
- **方案 C：不校验，靠折叠循环自然收敛**。

**讨论结果**：**选定方案 A**（用户拍板）。跨字段矛盾是配置编写错误，不存在合理的自动修正方向（clamp「往哪边压」本身是任意决策），报错最诚实；与 `trigger_ratio ∈ (0,1)` 硬校验同风格。边界取严格小于：`target == trigger` 时折叠到线上、新回合内容一进来就再触发，同样退化，一并拒绝，**仅在 `enabled=true` 时校验**（功能关闭时不因未用字段的矛盾拒绝启动，与 P1-7 的用户可关意图一致）。方案 B/C 放弃。验收：补校验测试与错误信息断言；`docs/daemon.example.toml` 补注释说明两线关系。

### P1-11 模板加载校验与渲染器占位符要求不一致

**位置**：`crates/visp-config/src/summary_template.rs:95-98` vs `crates/visp-context/src/compaction/summary_prompt.rs:56-58`

**问题**：加载在整份文件校验四个占位符；渲染器要求 `{messages}` 必须在 **user 段**。用户把 `{messages}` 只写 system 段时加载通过、运行期每次失败进冷却。

**候选方案**：

- **方案 A：加载时统一口径**——加载校验先 `split_sections`，在 user 段校验 `{messages}`（其余占位符维持整份文件校验），错误信息明确「`{messages}` 必须在 user 段」。
- **方案 B：渲染器放宽**——允许 `{messages}` 在任意段，渲染时填到实际所在段。

**讨论结果**：**选定方案 A**（用户拍板）。错误左移到加载期，加载/渲染口径统一，渲染器语义不动。方案 B 为不合理用法（`{messages}` 是主体内容，放 system 指令区不合语义）增加代码路径，放弃。验收：补测试——`{messages}` 只在 system 段的模板加载报错且错误信息含「user 段」。

### P1-12 零选项自由提问被当工具审批渲染

**位置**：`crates/visp-tui/src/event.rs:1411-1418`、`crates/visp-tui/src/service.rs:2583-2597`、`proto/visp.proto`

**问题**：TUI 用 `options.is_empty()` 区分审批与提问；零选项自由输入提问实时显示 Approve/Deny/Always Allow，回放却渲染 `❓` 问题块，实时/回放不一致。proto 与落库均无 `kind` 字段。

**候选方案**：

- **方案 A：组装侧补 `kind` 字段**——proto `UserQuery`/`UserQueryNotice` 与 `UserQueryInfo` 增加 `kind`（`approval|question`），组装时显式赋值，TUI 按 `kind` 分支；`UserQueryInfo` 加 `#[serde(default)] kind` 兼容旧库。
- **方案 B：TUI 端推断**——无 `kind` 时按「有选项 → 审批、无选项 → 自由提问」推断。

**讨论结果**：**选定方案 A**（用户拍板）。`kind` 就是干这个的字段，漏填是 bug，补上即可；显式字段永远优于接收端猜测。方案 B 的推断规则是隐式契约，将来出现「带选项的自由提问」（如多选问卷）即误判，放弃。验收：补测试——零选项自由提问实时渲染为问题块（非审批卡片）；旧库回放（无 `kind`）不 panic。

### P1-13 实时审批回显与回放块文本/路由不一致

**位置**：`crates/visp-tui/src/event.rs:75-108`、`crates/visp-tui/src/app.rs:1240-1246,1895-1908`

**问题**：实时只回显 `Approve` 标签且回显固定写主 tab；回放用 `approval_block_text`（含 detail/tool_name）且按 session_id 路由。子 agent 审批实时/回放不一致。

**候选方案**：

- **方案 A：单一事实源**——实时复用 `approval_block_text`（含 detail/tool_name），`ConfirmState` 保存 session_id，回显按 session 路由；实时与回放从同一份落库 `UserQueryInfo` 构造，仅实时路径多交互回调。
- **方案 B：只修路由，文本差异容忍**——回放块文本允许简化（标注「历史审批」），仅保证应答正确送达。

**讨论结果**：**选定方案 A**（用户拍板）。不一致的根源是实时/回放两处独立构造，收敛到单一事实源治本；渲染与路由同源后，回放审批的应答天然走对通道（子 agent 审批实时/回放一致）。方案 B 视觉不一致仍在，放弃。改动面较大（TUI 渲染 + 路由两处），属本批「一致性」主题内。验收：补测试——同一审批实时回显与回放块文本一致；子 agent 审批回显路由到正确 session。

### P1-14 Ctrl+C 不回显拒绝但 daemon 落 Deny 审计

**位置**：`crates/visp-tui/src/event.rs:791-796`、`crates/visp-core/src/agent_loop.rs:1848-1852,1103-1108`

**问题**：取消/超时路径也写 `Deny + timeout_or_cancel` 审计；TUI 注释假设「不落库」故不回显 → 重连回放出现幽灵审批块。

**候选方案**：

- **方案 A：中断时回显 + 审计标注来源**——TUI 回显「已中断（未响应审批）」；daemon 落审计标注为 `interrupted`（非用户 Deny），回放按标注渲染「因中断未响应」。
- **方案 B：取消路径不写审计**——审计链断档（工具未执行却查不到原因），不推荐。
- **方案 C：中断自动回显成显式 Deny**——用户未做决定却被记录为拒绝，语义最差，可能误伤 Always Allow 逻辑。

**讨论结果**：**选定方案 A**（用户拍板）。审计链完整（记录「审批因中断未响应」事实）、界面诚实（回显中断）、不把中断冒充成用户决定。改动 = TUI 一处回显 + 审计来源标注（`timeout_or_cancel` → 独立 `interrupted` 类别）。方案 B/C 放弃。验收：补测试——Ctrl+C 中断后审计记录为 interrupted 而非 Deny；回放渲染「因中断未响应」而非审批拒绝块。

### P1-15 `get_last_user_message` 不过滤 skip_context

**位置**：`crates/visp-db/src/message_repo.rs:239-253`、`crates/visp-daemon/src/service.rs:2249-2255`

**问题**：`/compact` 与自动压缩把摘要 user prompt 以 `skip_context=true` 落库；`last_user_message` 与 TUI `input_history` 混入摘要 prompt 而非用户最后一句话。

**候选方案**：

- **方案 A：查询处过滤**——`last_user_message` SQL 加 `AND skip_context = 0`；`user_inputs` 同步过滤 `skip_context` 与空内容，所有调用方自动受益。
- **方案 B：落库处不落**——摘要指令不落库或换存储位置。

**讨论结果**：**选定方案 A**（用户拍板）。`skip_context` 标记语义本就是「不当作用户内容」，查询时尊重它即可；摘要指令仍在库中可查（审计/调试需要），只是不混入用户输入历史。方案 B 动存储契约、影响面广，放弃。验收：补测试——`/compact` 后 `input_history` 上箭头翻到的是用户最后一句话而非摘要 prompt。

### P1-16 assistant 正文为空时 UserQuery 无落库载体

**位置**：`crates/visp-core/src/agent_loop.rs:1259-1275`

**问题**：`clean_text.is_empty()` 时不提交 assistant 消息，user_query 无处附着；实时事件照常发送 → 用户实时看到问题，重连后历史里只有答案没有问题。

**候选方案**：

- **方案 A：允许空 content 的 assistant 载体消息**——`clean_text` 为空但带 UserQuery 时仍提交空正文 assistant 消息（仅承载问题）。
- **方案 B：UserQuery 独立落表**——不依赖 assistant 消息，需动 schema、迁移、回放查询三处。

**讨论结果**：**选定方案 A**（用户拍板）。落库模型不变，「空正文不提交」规则的例外条件说清楚（有 UserQuery 时空正文也提交——问题即内容，不算垃圾空消息），回放查询零改动。方案 B 结构更干净但改动大，收益不成比例，放弃。验收：补测试——agent 无正文直接提问时，重连回放能看到问题块。

### P1-17 断线期间 pending 提问回放成只读 notice，agent 永久等待

**位置**：`crates/visp-tui/src/app.rs:792-800`、`proto/visp.proto:368-375`、`crates/visp-core/src/agent_loop.rs:2541-2558`

**问题**：回放 `UserQueryNotice` 明确不进入 pending/confirm 状态且无 query_id；daemon 等待回答不受 Chat 连接断开影响 → 问题在断线期间产生时 agent 永久等待，用户只能看到只读问题块无法回答。审批同理且连 notice 都没有。

**候选方案**：

- **方案 A：pending 提问回放为可交互块**——回放时区分「已回答（只读）」与「pending（可交互）」；pending 项重建为可交互块，与实时路径同一构造（复用 P1-13 单一事实源），应答路由回 agent。审批同理恢复 confirm。
- **方案 B：回放时自动作答**——送默认答案或取消提问让 agent 继续；答案非用户真实意图，agent 可能跑偏。
- **方案 C：pending 不回放**——用户不知道 agent 在等什么，比 B 更差。

**讨论结果**：**选定方案 A**（用户拍板）。唯一既解开死锁又不撒谎的方案；回放可交互块与实时块同源构造后，路由问题随 P1-13 一并解决。实现上 daemon 在 `JoinSession` 时对 pending_queries 重发实时 `UserQuery`（带 kind/query_id），或 notice 带 query_id + pending 标记由 TUI 恢复 confirm——实现期二选一，倾向前者（复用实时通道，少一条特殊路径）。方案 B/C 放弃。验收：补测试——断线期间产生的提问，重连后可作答且 agent 收到回答继续执行。

### P1-18 in-turn 模板路径按启动 cwd 解析，与其他入口不一致

**位置**：`crates/visp-daemon/src/main.rs:116-121` vs `turn_start_hook.rs:162-169` / `service.rs:1961-1966`

**问题**：配置注释说「相对项目根」，但 in-turn 在启动时按 daemon cwd join 一次，手动压缩按 `session.project_path`，turn-start 按 `working_dir`。多项目 daemon 或异目录启动时 in-turn 加载错模板并静默回退。

**候选方案**：

- **方案 A：统一按项目根解析**——配置层定义「相对项目根」解析 helper；in-turn 执行器按会话上下文（`session.project_path`）解析而非固定启动 cwd。
- **方案 B：统一按启动 cwd 解析**——把手动压缩也改成 cwd 基准。
- **方案 C：仅支持绝对路径/显式配置**——默认相对路径口径仍分叉。

**讨论结果**：**选定方案 A**（用户拍板）。模板是项目资产，按项目根解析是正确基准；三个入口（手动压缩 `session.project_path`、turn-start `working_dir`、in-turn 启动 cwd）统一走同一 helper。方案 B 为一致而把对的改成错的，不可取；方案 C 治标不治本，放弃。验收：补测试——daemon 从非项目目录启动时，in-turn 加载的是项目根下的自定义模板而非静默回退。

---

## P2（冗余/打磨）

### P2-19 summary_template 渲染函数是生产死代码

**位置**：`crates/visp-config/src/summary_template.rs:140-211`

**问题**：daemon 两处压缩都用 visp-context 的 `render_summary_prompt`；`SummaryTemplate::render`/`fill_placeholders` 无生产调用，且手写占位符长度常量易失同步。

**候选方案**：

- **方案 A：删除死代码**——只删 `render`/`fill_placeholders` 及其测试；config 作为「默认模板常量 + 加载逻辑」的家不变（`DEFAULT_SUMMARY_TEMPLATE`/版本标签/`REQUIRED_PLACEHOLDERS`/`load` 全保留）。
- **方案 B：与 visp-context 共用渲染实现**——需引入跨层依赖（或渲染下沉 config 层），为保留一份无人调用的代码不值。

**讨论结果**：**选定方案 A**（用户拍板）。架构分工是刻意的：常量在 config（默认值/常量数据的家）、渲染在 context（`summary_prompt.rs` 接受 `&str` 彻底解耦），config 里的 `render` 是解耦改造前的旧实现残留。删除后渲染真源唯一，手写占位符长度常量的漂移风险一并消除。方案 B 放弃（YAGNI：将来真需要再按当时依赖方向重建）。验收：`cargo build --workspace` + clippy 零 warning，确认无残留引用。

### P2-20 顶层 clamp 缺上界

**位置**：`crates/visp-config/src/config.rs:1144-1176`

**问题**：clamp 只有下界/单点上界，`keep_recent_turns=usize::MAX`、`max_summary_tokens=u32::MAX` 等极大值直接通过。

**候选方案**：

- **方案 A：计数类字段补上界，越界回退默认值 + warning**——与现有下界 clamp 风格一致（宽容修正 + 日志）。
- **方案 B：只 warning 不回退**——荒谬值照样生效，等于没拦。
- **方案 C：校验拒绝启动**——与现有宽容修正风格不符，且字段属性能/预算类非正确性类，过重。

**讨论结果**：**选定方案 A**（用户拍板）。上界取值实现期按各字段实际语义定（如 `keep_recent_turns` 千量级），覆盖**顶层 compaction 字段**（`keep_recent_turns`/`max_summary_tokens` 等）；in-turn 段的字段归 P1-9 处理，两处不重复。越界回退默认值并写 warning。方案 B 拦不住、方案 C 过重，均放弃。验收：补测试——`usize::MAX` 级输入被 clamp 到上界并产生 warning。

### P2-21 core InTurnPolicy Default(关) vs config 缺省(开) 语义陷阱

**位置**：`crates/visp-core/src/compaction.rs:79-88` vs `crates/visp-config/src/config.rs:1003-1015`

**问题**：生产路径由 `policy_from_section` 覆盖故当前不冲突，但未来直接构造 `CompactionPolicy` 的新入口会得到「关」的 in-turn。

**候选方案**：

- **方案 A：core 默认改为与 config 缺省一致（开）**。
- **方案 B：保持 core 默认（关）+ 文档标注 + 提供 `from_section` 统一入口**。
- **方案 C：删除 core `Default` 实现**——破坏现有 `..Default::default()` 用法，改动面大。

**讨论结果**：**选定 B 骨架 + 默认开**（用户拍板：同意 B 但要求默认为开）。已验证安全性：`agent_loop.rs:506` 触发判定在 `in_turn_compactor` 缺失时直接 `return false`（安全空转，不报错），故「默认开 + 未装配执行器」无风险。最终口径：① core `InTurnPolicy::default()` 改为 `enabled: true`，与 config 缺省一致；② 仍提供 `CompactionPolicy::from_section` 作为生产构造唯一入口；③ 文档标注 `Default` 反映产品缺省、无执行器时安全空转。方案 C 放弃。验收：补测试——直接 `InTurnPolicy::default()` 为开；无 compactor 时触发判定短路不折叠。

### P2-22 每回合重读模板文件 + 重复 fallback warning

**位置**：`crates/visp-daemon/src/turn_start_hook.rs:162-176`

**问题**：每个主 agent 回合都读模板文件；模板损坏时每回合重复 warn。

**候选方案**：

- **方案 A：会话级（或进程级）加载一次，缓存复用**——模板启动时定格，warning 只出现一次；运行中改模板需重开会话生效。
- **方案 B：mtime 缓存失效检测**——兼顾热更新，但每回合仍有 stat IO，为不存在的需求付复杂度。
- **方案 C：维持现状，仅 warning 去重**——重复 IO 不解决。

**讨论结果**：**选定方案 A**（用户拍板）。模板是配置资产，启动时定格是干净语义（与 daemon.toml 同待遇）；mtime 热更新为不存在的需求付复杂度，放弃。实现：模板**按会话解析并缓存**——解析基准遵循 P1-18（按项目根），会话内首个回合加载一次后复用，warning 只出现一次；不采用进程级单份缓存（多项目 daemon 下与 P1-18 的项目根解析矛盾）。运行中改模板需重开会话生效。方案 B/C 放弃。验收：补测试——多回合仅首次加载读盘；模板损坏时 warning 只出现一次。

### P2-23 approval 表无唯一约束，重复记录回放静默取最后一条

**位置**：`crates/visp-db/src/approval_repo.rs:18-31`、`crates/visp-daemon/src/service.rs:2173-2178`

**问题**：append-only INSERT 无 `UNIQUE(session_id, tool_call_id)`；回放 HashMap 后者覆盖前者。

**候选方案**：

- **方案 A：加 UNIQUE 约束 + 落库 upsert**——schema 建 `UNIQUE(session_id, tool_call_id)` 索引，落库改 `INSERT ... ON CONFLICT DO UPDATE`（后写覆盖先写，语义与现状一致）。
- **方案 B：只改查询去重，不动 schema**——零迁移，但脏数据仍在，人工查表审计仍见重复行。
- **方案 C：应用层先查后插**——有并发竞态窗口，且比 upsert 啰嗦。

**讨论结果**：**选定方案 A**（用户拍板）。约束在数据库层兜底才是真保证；upsert「后写生效」与现状语义一致，行为不变。迁移注意：建索引前先清理存量重复行（每组保留最新一条）。方案 B/C 放弃。验收：补测试——同 (session_id, tool_call_id) 重复落库后表内仅一条且为最新状态；回放取到唯一记录。

### P2-24 空 "Other" 回答照发落库空 User 消息

**位置**：`crates/visp-tui/src/event.rs:857-863`

**问题**：空白输入跳过回显但仍 `send_response` → daemon 落空 User 消息，`user_inputs`/`input_history` 可能多空条目。

**候选方案**：

- **方案 A：daemon 入口拦截**——Other 类型且 trim 后为空 → 不落库、不送 agent，视作**取消提问**（agent 收到取消信号自行决定重问或继续）。
- **方案 B：TUI 前端拦截**——只防一条路，ACP/CLI 仍可发空回答，多处重复校验。
- **方案 C：不拦靠模型容错**——垃圾落库 + 模型困惑，最差。

**讨论结果**：**选定方案 A**（用户拍板）。服务端校验是唯一收口，所有前端自动受益；语义上「空 Other = 没有回答」，视作取消比送给 agent 更诚实。方案 B/C 放弃。验收：补测试——空/纯空白 Other 回答不产生 User 消息落库、提问转为取消态；非空白回答不受影响。

### P2-25 选项<2 的提问 Esc 回显成 "Deny"

**位置**：`crates/visp-tui/src/event.rs:79-86,888-892`

**问题**：`confirm_reply_echo` 越界索引无条件回落审批标签；Esc 固定发 index 1 → 单选项提问实时回显 `Deny`，daemon 落库空文本。

**候选方案**：

- **方案 A：按提问 kind 区分 Esc 回显文本与审计值**——审批类 Esc → "Deny"（与 P1-14 Ctrl+C 行为对齐）；非审批类 Esc → "Cancel"。Esc 行为不变（都是取消提问），只改回显文本与落库值。
- **方案 B：统一 Esc 回显 "Cancel"**——掩盖审批场景「工具被拒」的事实，与审计 Deny 不一致。
- **方案 C：非审批类禁用 Esc**——强制回答，交互粗暴。

**讨论结果**：**选定方案 A**（用户拍板）。实现：`confirm_reply_echo` 越界索引不再无条件回落审批标签（仅 `options.is_empty()` 时回落）；Esc 发送的越界 index 在非审批 kind 下构造 Cancel 回显，daemon 落库对应文本而非空文本。方案 B/C 放弃。验收：补测试——单选项提问 Esc 回显 Cancel 且落库非空；审批 Esc 仍为 Deny。

### P2-26 回放审批块忽略 tool_call_id，无 ToolResult 时堆到末尾

**位置**：`crates/visp-tui/src/app.rs:802-810`、`crates/visp-daemon/src/service.rs:2165-2179`

**问题**：审批后工具被取消/崩溃时无 ToolResult，daemon 回放末尾补发，TUI 直接 append → 审批块与 ToolCall 分离到会话末尾。

**候选方案**：

- **方案 A：按 tool_call_id 关联定位**——回放时找到对应已渲染 ToolCall/AgentCall 插入其后（工具调用之后、ToolResult 之前）；找不到对应消息（跨会话截断等）回落 append 并保持顺序稳定。
- **方案 B：维持堆末尾并文档化**——回放时序错误保留，回放价值打折。
- **方案 C：无 ToolResult 的审批块不回放**——丢信息，审计不完整。

**讨论结果**：**选定方案 A**（用户拍板）。tool_call_id 已在库中，仅补回放构造的关联逻辑，无需 schema 变更。方案 B/C 放弃。验收：补测试——审批后工具被取消（无 ToolResult）时，回放审批块紧随对应 ToolCall 而非堆到末尾；tool_call_id 无匹配时回落 append。

---

## 3. 修复顺序（已定稿）

按依赖与改动面分 5 批，批内条目可并行、批间按序：

1. **剪裁子系统**：P0-1、P0-2、P0-4、P1-5（同一批账本口径设计；P0-1 与 P0-2 的回写路径联动，先定「剪裁持久化」实现再动代码）
2. **并发隔离**：P0-3（独立小改，与批次 1 无文件交集，可并行）
3. **config 校验层**：P1-7、P1-8、P1-9、P1-10、P1-11、P2-20（一批；P1-8 的统一校验管线先做，为 P1-9/P1-10/P2-20 打底。P2-21 虽在本批讨论，但改动在 visp-core（`Default` + `from_section`），实施归入本批但独立提交）
4. **TUI/落库回放一致性**：P1-12、P1-13、P1-14、P1-15、P1-16、P1-17、P2-23、P2-24、P2-25、P2-26（一批，含 proto 变更；批内顺序：P1-12 的 `kind` 字段先落，P2-25 的 Esc 按 kind 区分依赖它；P1-13 的单一事实源先落，P1-17 的回放可交互块复用它）
5. **杂项**：P1-6（core 侧 `target_tokens` 计算）、P1-18 + P2-22（模板解析统一与按会话缓存，两项联动同批）、P2-19（死代码删除）
