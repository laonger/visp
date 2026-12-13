# 存量会话 system prompt 模板启动刷新设计

日期：2026-12-13
状态：草案（待评审）

## 1. 目标

**一句话**：daemon 启动时，把存量主会话的 `system_prompt_template` 对齐到"当前会加载到的模板"，使内置默认 prompt 的演进（如 2026-12-12 新增的自明性段落）能作用于老会话，且不引入版本号机制。

**背景**：`system_prompt_template` 目前是会话创建时的一次性快照（`SessionManager::create` 调 `load_system_prompt_template` 后存库，2026-06-13 随持久化功能引入）。设计文档 `2026-06-13-visp-design-session-resume.md` §3 当时就记录了"恢复会话使用创建时模板、不反映后续修改"是有意的设计选择，但该结论只覆盖了 `.visp/system-prompt.md` 被修改的场景，未覆盖**内置默认 `DEFAULT_SYSTEM_PROMPT` 本身演进**的情况——老会话永远停留在旧默认上。

**语义转变**：模板从"创建时快照"变为"可被启动刷新的派生状态"。刷新后，会话恢复（resume）复现的是"最近一次 daemon 启动时的模板口径"，而非"会话创建时的口径"。这是一次明确接受的语义变更。

## 2. 现状关键事实（设计依据）

以下事实来自代码核实，是本方案成立的前提：

1. **模板加载优先级**（`visp-config/src/prompt.rs`）：项目 `.visp/system-prompt.md` → 全局 `~/.config/visp/system-prompt.md` → 内置默认。因此对比基准必须是 `load_system_prompt_template(session.project_path)` 的返回值，而非内置默认常量——否则使用自定义文件的会话会被错误覆盖。

2. **主会话 appendix 每回合重新追加**（`visp-agent/src/orchestrator.rs:629`）：agent 定制 prompt + 动态 sub-agent 委派指南在每次 loop start（`start_loop` 成功后）追加到模板尾部。因此启动时把主会话模板重置为当前 base，下一回合 appendix 自动补回且内容基于当前 registry，**无实际损失**；还顺带清掉了"每回合重复追加导致模板无限膨胀"的已知缺陷（`2026-09-24-reload-design.md` §已知缺陷）。

3. **子会话模板不可盲目覆盖**（`visp-core/src/session.rs:329`、`orchestrator.rs:969`）：子会话模板含 `"You are agent \"...\""` 身份前缀，且 `agent_def.system_prompt` 只在 spawn 时追加一次、**不会**每回合补回。覆盖后无法自愈。

4. **prompt 快照与存储模板无数据依赖**（`visp-daemon/src/prompt_snapshot.rs:62`）：快照的 `build_record` 从 `load_system_prompt_template(working_dir)` **重新组装** system 部分，不读取任何会话的存储模板。快照口径 = "新会话将发送什么"。

5. **启动时已有一次快照捕获**（`main.rs:584-608`）：仅 sqlite driver；为旁路写入单开独立连接；捕获（含最长 30s 的探测 LLM 调用）在后台 task 中 fire-and-forget，受 `CaptureLock` 串行化；失败仅 warn。

6. **`list_by_project` 已存在**（`visp-db/src/session_repo.rs:91`）：可按 project_path 过滤会话，无需全表扫描后过滤。

## 3. 方案

### 3.1 刷新判定规则

**范围**（三个过滤条件，全部满足才参与刷新）：

- 存储驱动为 sqlite（memory driver 无持久化目标，与快照的跳过口径一致）；
- `project_path` 等于 daemon 当前工作目录（daemon 只服务 cwd 会话，resume 要求 `-p` 匹配）；
- `parent_id` 为空的主会话（子会话按事实 3 排除）。

**判定**：对每个候选会话，令 `loaded = load_system_prompt_template(session.project_path)`：

- 若存量模板**为空** → 视为过期，直接写回 `loaded`（空模板会话发不出 system prompt，不能被前缀判定静默跳过）；
- 若存量模板**以 `loaded` 为前缀** → base 未变（appendix 追加在尾部，不影响前缀），跳过，零写回；
- 否则 → base 过期（旧默认）或模板来源文件已变更/删除，将存量模板写回为 `loaded`。

路径比较口径：`project_path == working_dir` 及 `load_system_prompt_template` 的入参，均沿用 resume 的 `-p` 匹配口径（同一规范化方式），不另行发明比较逻辑。

用前缀判定而非"不相等就写"，是因为多数有历史回合的会话模板 = base + appendix，必然不等于 base；前缀判定把"base 未变"的会话精确排除，避免每次启动的无谓写回。已知理论局限：若未来内置默认只在尾部追加段落、且某会话 appendix 恰好等于新增内容，会被误判为"未变"而跳过——概率趋近于零，明确接受。

**边界语义**（明确接受）：

- 项目自定义文件被**删除** → `loaded` 回落为内置默认，老会话模板跟随变为默认（"跟随当前配置"语义的自然结果）；
- 自定义文件被**修改** → 老会话跟随新内容（与快照口径一致）。

### 3.2 执行时机与落点

挂在启动序列 8.7.6（`main.rs` 快照捕获处，约 `main.rs:584-608`）：

1. 复用为快照打开的同一个 `SqliteSessionStore` 连接。注意所有权时序：`SqliteSessionStore::open` 返回的 store 会立即被 move 进 `SnapshotDeps::from_config`，刷新必须插在 open 与 `from_config` 之间、对同一连接同步执行；
2. **同步**执行刷新（纯字符串对比 + 少量 UPDATE，无 LLM 调用，开销可忽略）；
3. 刷新完成后才 `spawn_snapshot_capture`。

顺序约束的理由：见 §4 的并发分析——先刷新后捕获，保证快照与存量会话在同一启动周期内口径一致，且消除双连接并发写 SQLite 的锁竞争面。刷新同步完成于启动序列内，早于 orchestrator 启动（§8.8）和 server bind，无运行时并发写。

**失败语义**：逐会话容错——单个会话的 load 或 UPDATE 失败仅记 warn，继续处理其余会话；整体失败（如 open store 失败）跳过刷新，仅告警，不阻塞启动（与快照捕获的旁路语义一致）。下次启动自然重试（判定幂等）。

### 3.3 写回方式

新增一个轻量 repo 方法：仅更新 `system_prompt_template` 单列。不采用现有 `SessionRepo::update`（全量 read-modify-write），理由：

- 全量写回会把 `updated_at` 刷成当前时间，扰动会话列表/恢复 UI 的时间语义；
- 全量写回需要先 `get` 整行再整行写回，启动场景下虽无并发，但单列更新语义更精确、风险面更小。

### 3.4 reload 路径（开放问题，本期默认不做）

`.visp/system-prompt.md` 修改会触发 reload 并重捕快照，但存量会话模板在 reload 时**不**刷新，直到下次 daemon 重启。即：reload 后"新会话口径"与"存量会话口径"存在分叉窗口。是否把同一刷新逻辑挂到 reload 重捕点（`service.rs:1343` / reload 钩子），见问题清单 Q1。

## 4. 与 prompt 快照功能的关系（重点审查结论）

**结论：无矛盾，且语义互补。**逐项核对如下：

| 检查项 | 结论 |
|---|---|
| 数据流 | 无交集。快照从 `load_system_prompt_template` 重新组装（事实 4），不读会话存储模板；刷新只写 `session` 表，不碰 `prompt_snapshot` 表。 |
| token 口径 | 快照 `tokens` 由探测调用对"当前 load 组装出的 prompt_text"测得；会话侧 `system_tokens_override` 每回合重查。刷新使恢复会话实际发送的 system 与快照组装口径**更一致**，压缩预算的近似偏差缩小而非扩大。 |
| hash/diff 告警 | 快照 hash 变化时的 diff 告警逻辑独立于本方案，不受影响。 |
| 并发写 | 唯一交互点。启动时快照在独立连接后台写库；若刷新另开连接，存在与快照 upsert 并发写 SQLite 的 `SQLITE_BUSY` 风险。方案 §3.2 用"同一连接 + 先刷新后捕获"消除。 |
| 语义一致性 | 快照注释声称"base 模板来源与 `SessionManager::create` 创建主会话时完全同源"。刷新后该声明扩展成立："与**恢复的**主会话实际使用的 base 也同源"（appendix 除外，快照本就不含会话级 appendix 状态，这是既有近似，非本方案引入）。 |
| reload 重捕 | reload 只重捕快照、不刷新模板 → 分叉窗口（§3.4，Q1）。 |

## 5. 不做什么

- 不做模板版本号、不做 schema 迁移；
- 不刷新子会话（`parent_id` 非空）；
- 不处理 memory driver；
- 不改动 `agent_loop` 的模板读取路径（仍是每回合 `get_system_prompt`）；
- 不在会话运行中刷新（启动时 orchestrator 未启动，无运行中会话；daemon 重启本身会终止所有 loop）；
- 不清理 appendix 重复累积的历史存量（刷新写回时旧 appendix 随模板整体被替换，自然清零；未触发刷新的会话不动）。

## 6. 验收标准

1. 内置默认演进后：基于旧默认创建、无任何追加的会话，启动后被刷新为新默认；
2. 含 appendix 的会话：base 过期时被刷新，且下一回合 appendix 正常补回（委派指南、agent 定制不丢失）；
3. base 未变的会话：启动刷新零写回（测试口径：repo 单列 UPDATE 方法返回 affected rows 为 0，测试聚合断言；生产侧加一条 debug 日志记录本次启动刷新的会话数）；
4. 子会话：任何情况下不被刷新（身份前缀与 spawn 追加物完好）；
5. 项目自定义文件变更/删除：会话模板跟随当前 load 结果；
6. `updated_at` 不因刷新而变化；
7. 快照功能行为不变：hash、tokens、upsert 语义、reload 重捕均与现状一致；
8. memory driver 与刷新失败路径：仅 warn，启动不受阻。
