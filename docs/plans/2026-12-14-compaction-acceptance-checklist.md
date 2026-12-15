# 上下文压缩验收清单（剪裁 + 回合内压缩）

- 日期：2026-12-14
- 范围：`[pruning]` 工具输出剪裁（P0-1/P0-2/P0-4/P1-5）与 `[compaction.in_turn]` 回合内压缩（P0-3/P1-6/P1-18/P2-22 等）
- 关联文档：`docs/design/2026-12-13-in-turn-compaction-design.md`、`docs/design/2026-12-13-review-remediation-design.md`、`docs/plans/2026-12-14-review-remediation-plan.md`
- 配套脚本：`scripts/acceptance-compaction.sh`（`gate` / `env` / `config-check` / `verify` / `db`）

本清单分两段：**自动化部分**（脚本可判定，CI 可跑）与**手工部分**（需要真实 TUI 会话与模型调用）。手工部分用两个互斥 profile：

| Profile | 打开 | 关闭 | 目的 |
|---|---|---|---|
| **P** | `[pruning]` | `[compaction]`、`[compaction.in_turn]` | 只看剪裁行为 |
| **C** | `[pruning]`、`[compaction.in_turn]` | — | 只看回合内折叠行为 |

两个 profile 都关掉回合起点压缩的抢跑（P 直接 `enabled=false`，C 把 `trigger_ratio` 抬到 0.95），保证被测机制是唯一的触发源。

---

## 1. 前置条件

1. 本地已装 `protoc`（`crates/visp-proto/build.rs` 依赖），否则 `cargo build` 直接失败。
2. 已构建 daemon：`cargo build -p visp-daemon`（脚本默认用 `target/debug/visp-daemon`）。
3. `sqlite3` 可用（`db` 子命令用）。
4. 手工部分需要两个终端：daemon 与 TUI（TUI 工作目录必须是仓库根）。
5. 模型 endpoint：脚本生成的配置用 `api_key = "dummy-key-for-acceptance"`，**只能验证不依赖模型返回的路径**（剪裁、触发判定、切割点选择、配置校验）。若要验证摘要质量与失败冷却，把 `api_key` / `model` / `base_url` 换成真实值。

---

## 2. 自动化部分

### 2.1 `gate`：workspace 门禁

```bash
scripts/acceptance-compaction.sh gate
```

等价于 CI 顺序执行 `cargo build --workspace` → `cargo clippy --workspace -- -D warnings` → `cargo fmt -- --check` → `cargo test --workspace`，任一失败即中止。

> 已知偶发：`filewatch_integration` 计时敏感，并行跑会挂。串行复验：`cargo test --workspace --test-threads=1`。

### 2.2 `config-check`：配置校验负例（不需要模型）

```bash
scripts/acceptance-compaction.sh config-check
```

生成 5 份配置，4 份必须被启动期拒绝（退出码非 0 + stderr 含指定关键字），1 份必须正常启动。

| 用例 | 构造 | 期望 |
|---|---|---|
| `c1_bad_base_ratio` | `[compaction] target_ratio=0.8 > trigger_ratio=0.75` | 拒绝，关键字 `invalid [compaction] ratios` |
| `c2_bad_in_turn_ratio` | `[compaction.in_turn] trigger_ratio = 1.0`（越界） | 拒绝，关键字 `invalid [compaction.in_turn] trigger_ratio` |
| `c3_relation_when_enabled` | `in_turn.enabled=true` 且 `target_ratio(0.70) >= in_turn.trigger_ratio(0.60)` | 拒绝，关键字 `invalid compaction ratio relation` |
| `c4_relation_ignored_when_disabled` | 与 c3 同样矛盾，但 `in_turn.enabled=false` | **正常启动**（关闭态不校验关系） |
| `c5_template_missing_messages` | `summary_template_path` 指向 user 段缺 `{messages}` 的模板 | 拒绝，关键字 `messages` |

对应 P1-9 / P1-10 / P1-11：字段越界在**加载期**拒绝，不等到运行期；`target_ratio >= trigger_ratio` 这类关系约束只在 `enabled = true` 时生效（关闭态允许任意残留值，避免用户临时关闭就被卡住）。c4 是这条口径的回归保护。

### 2.3 生成 profile 配置

```bash
ACC_DIR=/tmp/visp-acc scripts/acceptance-compaction.sh env P
ACC_DIR=/tmp/visp-acc scripts/acceptance-compaction.sh env C
```

`env` 必须带 `P` 或 `C`，缺参数/写错会直接打印用法并返回 2。脚本用 `sh` 调用也可以（内部会 re-exec 到 bash），但推荐直接 `./scripts/acceptance-compaction.sh`。

生成 `/tmp/visp-acc/{P,C}/daemon.toml` 并打印启动命令。预算统一取 `max_context_tokens = 8000`、`max_output_tokens = 1024`——压低窗口是为了让手工验收在 5–8 次大工具输出内就能越过触发线；真实场景按 16000/2048 观察时结论相同。

---

## 3. Profile P：剪裁

### 3.1 触发线怎么算

`crates/visp-context/src/engine.rs:64` 的 `compute_deficit`：

```
available = max_context_tokens − output_reserve − system_tokens
触发条件：projected > available + safety_margin_tokens
```

按 P 的配置（8000 / 1024 / safety 500）与 `system_tokens ≈ 2000` 估算：

```
available ≈ 8000 − 1024 − 2000 = 4976
触发线   ≈ 4976 + 500 = 5476 tokens
```

单条工具输出在上下文层被截到 8000 字符（≈2000 token），所以**约 3 条满长度工具输出即可越线**。实际值以日志 `prompt built ... estimated_tokens` 与 `in-turn compaction not triggered` 里的 `trigger_line` 为准。

### 3.2 操作步骤

1. 终端 1：

   ```bash
   cargo run -p visp-daemon -- --config-dir /tmp/visp-acc/P 2>&1 | tee /tmp/visp-acc/P/daemon.log
   ```

2. 终端 2（工作目录 = 仓库根）：`VISP_CONFIG_DIR=/tmp/visp-acc/P cargo run -p visp-tui`，新建会话。

   **必须带 `VISP_CONFIG_DIR`**：TUI 省略 `--addr` 时读该目录 `daemon.toml` 的 `[daemon].listen_addr`（本 profile 是 `[::1]:51051`）。不带就会连到 `[::1]:50051`——那是你平时 `~/.config/visp` 配置的 daemon，日志里看不到任何 `pruning` 记录。两个终端也不能用 `&&` 串成一行（daemon 是前台常驻进程）。
3. 发一条提示词，让 agent 在一个回合里连续读取多个大文件：

   ```
   依次完整读取这些文件，每个读完不要总结，直接读下一个：
   Cargo.lock、crates/visp-core/src/agent_loop.rs、crates/visp-config/src/config.rs、
   crates/visp-db/src/store.rs、crates/visp-tui/src/app.rs
   ```

4. 回合结束后再发一轮简短提问（例如「继续」），让下一轮请求重新构建发送视图——这一步是 P0-1 的关键：**剪裁结果必须在下一轮仍然生效**。

### 3.3 断言

```bash
scripts/acceptance-compaction.sh verify P /tmp/visp-acc/P/daemon.log
scripts/acceptance-compaction.sh db /tmp/visp-acc/P/visp.db
```

| # | 断言 | 判定方式 | 期望 |
|---|---|---|---|
| P-1 | 剪裁确实触发 | `grep -c "pruning writebacks applied to history"` | ≥ 1 |
| P-2 | 回写方向正确 | 每条剪裁日志的 `delta` 为负数 | 无正向 delta |
| P-3 | 回合内压缩未参与 | `grep -c "in-turn compaction folded"` | 0 |
| P-4 | 跨请求不回归（P0-1） | 比较剪裁前后两轮 `prompt built` 的 `estimated_tokens` | 剪裁后一轮明显低于剪裁前一轮 |
| P-5 | DB 未被占位符污染 | `select count(*) from message where content like '%[Tool output pruned%'` | 0 |
| P-6 | DB 保留原文 | `db` 子命令「原文保留长度」 | > 8000（说明落库的是原始工具输出） |
| P-7 | 索引按会话隔离（P0-2） | 开两个会话并发重复步骤 3，比对日志 `session_id` | 各会话 `delta` 独立，无跨会话串扰 |

P-4 / P-6 合起来说明 P0-1 的落地口径：**剪裁是内存态的真实替换（发送视图 + 锚点账本一致），DB 保留工具执行时的原文**。重启 daemon 后 history 从 DB 重载、索引重建，会重新剪一次——这是设计预期（索引不持久化），不是回归。

---

## 4. Profile C：回合内压缩

### 4.1 触发线怎么算

`crates/visp-core/src/agent_loop.rs` 的 `maybe_compact_in_turn`：

```
available     ≈ 8000 − 1024 − 2000 = 4976
回合内触发线  = available × trigger_ratio(0.60) ≈ 2986 tokens
```

守卫条件（任一不满足即不触发，日志 `in-turn compaction not triggered` 会打印 `occupied` / `trigger_line` 便于定位）：

- `in_turn.enabled = true` 且 compactor 已注入；
- `iteration >= min_iteration(2)`；
- 本回合折叠次数 `< max_per_turn(2)`；
- 不在失败冷却窗口（`failure_cooldown_iterations = 3`）；
- 存在合法切割点（日志 `no eligible cut point` 表示被折叠段不足 `keep_recent_iterations`）。

折叠只影响**后续请求的发送视图**，不改 `ctx.history`、不落库。

注意 Profile C 里剪裁也是开着的（真实默认配置即如此）。回合内触发线（≈2986）低于剪裁触发线（≈5476），所以正常情况下先看到 `folded`；若日志里先出现 `pruning writebacks` 再出现 `folded`，说明单轮输出已经一次越过剪裁线，属于预期内的顺序差异，不影响 C-1…C-10 的判定。

### 4.2 操作步骤

1. 终端 1：

   ```bash
   cargo run -p visp-daemon -- --config-dir /tmp/visp-acc/C 2>&1 | tee /tmp/visp-acc/C/daemon.log
   ```

2. 终端 2：`VISP_CONFIG_DIR=/tmp/visp-acc/C cargo run -p visp-tui`，新建会话（同样必须带 `VISP_CONFIG_DIR`，理由见 3.2）。
3. 发一条**单回合多迭代**的提示词（关键：不要让它一轮就结束）：

   ```
   逐个完整读取以下文件并逐个复述其结构，每个文件之间不要总结、不要停：
   Cargo.lock、crates/visp-core/src/agent_loop.rs、crates/visp-config/src/config.rs、
   crates/visp-db/src/store.rs、crates/visp-tui/src/app.rs、crates/visp-context/src/engine.rs
   ```

4. 折叠发生后继续追问被折叠内容（例如「你读的第一个文件里 `version` 字段值是什么」），验证摘要保留了关键信息。

### 4.3 断言

```bash
scripts/acceptance-compaction.sh verify C /tmp/visp-acc/C/daemon.log
scripts/acceptance-compaction.sh db /tmp/visp-acc/C/visp.db
```

| # | 断言 | 判定方式 | 期望 |
|---|---|---|---|
| C-1 | 至少折叠一次 | `grep -c "in-turn compaction folded"` | ≥ 1 |
| C-2 | 正常路径无失败 | `grep -c "in-turn compaction failed; cooldown started"` | 0 |
| C-3 | 回收量为正 | 每条折叠日志 `reclaimed_tokens >= 1` | 无 0/负值 |
| C-4 | 折叠后占用下降 | `verify`（逐行比对 `occupied_before` / `occupied_after`） | 每行成立 |
| C-5 | 折叠范围限于本回合 | 日志 `up_to_index` 与 `folded_messages` | 折叠段起点 ≥ 本回合起点 |
| C-6 | 摘要预算受控（P1-6） | `verify`（`summary_tokens` 上限，可用 `ACC_MAX_SUMMARY` 覆盖） | ≤ `max_summary_tokens(400)` |
| C-7 | 摘要流式回显 | TUI 中出现摘要流式输出，且归属当前会话（P0-3） | 无跨窗口串流 |
| C-8 | 摘要不落库（P1-16 口径） | `db` 子命令「回合内摘要是否落库」 | 0 行 |
| C-9 | 不新增 checkpoint | `db` 子命令「checkpoint」 | 数量与折叠前一致 |
| C-10 | 摘要质量 | 追问被折叠文件的关键字段 | 回答正确（需真实模型 key） |

C-7 的并发版本（P0-3 验收）：同时开两个 TUI 会话各跑一遍步骤 3，两个窗口的摘要流必须各自回到自己的会话，不互覆。

---

## 5. 交叉断言（两个 profile 都适用）

| # | 断言 | 做法 |
|---|---|---|
| X-1 | 子 agent 不受影响 | `apply_to_sub_agents = false` 时，`task` 子 agent 回合内不出现 `in-turn compaction folded` |
| X-2 | 重启后自洽 | 重启 daemon 继续同一会话：P 会重新剪一次（原文从 DB 回来），不报错、不重复占位符叠加 |
| X-3 | 会话删除清理 | 会话删除后不再出现该 `session_id` 的剪裁/折叠日志；per-session trimmer 已随 `delete_session` 清理 |
| X-4 | 关闭态零开销 | `[compaction.in_turn] enabled=false` 时日志中既无 `not triggered` 也无 `folded`（守卫在注入前短路） |

---

## 6. 故障排查

| 现象 | 可能原因 | 处理 |
|---|---|---|
| `verify` 报 folded=0，日志有 `not triggered` 且 `occupied` 远低于 `trigger_line` | 上下文没到线 | 继续加大工具输出，或把 `max_context_tokens` 调小 |
| 日志 `skipped: no eligible cut point` | `keep_recent_iterations` 过大 / 单 iteration 太短，没有可折叠段 | 降 `keep_recent_iterations`，或让单个 iteration 产出更多消息 |
| 日志 `failed; cooldown started` | 摘要模型调用失败（dummy key 无效、网络、限流） | 换真实 key；确认 `failure_cooldown_iterations` 生效后本回合不再重试 |
| `config-check` 全部失败 | `target/debug/visp-daemon` 不存在 | 先 `cargo build -p visp-daemon` |
| P 里出现 `folded` | profile 覆盖失效 | 检查 `[compaction.in_turn] enabled=false` 是否被后置配置段覆盖 |
| `verify` 报「剪裁日志 delta 全为负」失败 | 回写把原文换成了更大的占位符 | 检查占位符文案长度与 `min_reclaim_tokens(200)` 过滤 |

---

## 7. 结果记录

| 项 | 结果 | 备注 |
|---|---|---|
| `gate` | ☐ 通过 ☐ 失败 | |
| `config-check`（5 例） | ☐ 全拒绝 ☐ 有漏网 | |
| Profile P：P-1…P-7 | ☐ 全通过 ☐ 失败项： | |
| Profile C：C-1…C-10 | ☐ 全通过 ☐ 失败项： | |
| 交叉：X-1…X-4 | ☐ 全通过 ☐ 失败项： | |
| 真实模型复跑（3 次） | ☐ 稳定 ☐ 偶发： | |
