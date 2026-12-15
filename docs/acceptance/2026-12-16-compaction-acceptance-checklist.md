# 上下文压缩验收清单（剪裁 + 回合内压缩）

- 日期：2026-12-16
- 范围：`[pruning]` 工具输出剪裁（P0-1/P0-2/P0-4/P1-5）与 `[compaction.in_turn]` 回合内压缩（P0-3/P1-6/P1-18/P2-22）
- 设计依据：`docs/design/2026-12-13-in-turn-compaction-design.md`、`docs/design/2026-12-13-review-remediation-design.md`
- 全部步骤用手工命令完成，不依赖额外脚本。

两个互斥 profile，保证被测机制是唯一触发源：

| Profile | 打开 | 关闭 | 测什么 |
|---|---|---|---|
| **P** | `[pruning]` | `[compaction]`、`[compaction.in_turn]` | 只测剪裁 |
| **C** | `[pruning]`、`[compaction.in_turn]` | `[compaction]` 的 `trigger_ratio` 抬到 0.95 | 只测回合内折叠 |

预算统一 `max_context_tokens = 8000`、`max_output_tokens = 1024`（压低窗口，让 3–5 条大工具输出就能越线）。

---

## 0. 前置条件

- [ ] `protoc` 已安装（`crates/visp-proto/build.rs` 依赖，缺了 `cargo build` 直接失败）
- [ ] `sqlite3` 可用
- [ ] 两个终端：daemon 与 TUI；**TUI 工作目录必须是仓库根**
- [ ] 若要验证摘要质量/失败冷却：把配置里的 `api_key = "dummy-key-for-acceptance"` 换成真实 key、`model` 换成可用模型
- [ ] 验收端口空闲：`lsof -nP -iTCP:51051 -sTCP:LISTEN` 无输出

---

## 1. 自动化门禁（不需要模型）

- [ ] 按 CI 顺序执行，任一失败即停：

  ```bash
  cargo build --workspace
  cargo clippy --workspace -- -D warnings
  cargo fmt -- --check
  cargo test --workspace -- --test-threads=1
  ```

  - `filewatch_integration` 计时敏感，并行会挂，所以用 `--test-threads=1`

---

## 2. 配置校验（加载期拒绝，5 例）

先写一份不含 compaction 段的基础配置，再逐例追加段落：

```bash
mkdir -p /tmp/visp-acc/neg
cat > /tmp/visp-acc/neg/base.toml <<'EOF'
[daemon]
listen_addr = "[::1]:51101"
log_level = "debug"

[storage]
path = "/tmp/visp-acc/neg/visp.db"

[llm]
default = "Acc/Test"

[[llm.models]]
name = "Test"
provider = "Acc"
protocol = "openai"
wire = "openai"
model = "gpt-4o-mini"
api_key = "dummy-key-for-acceptance"
max_context_tokens = 8000
max_output_tokens = 1024
EOF
```

每例的做法：拼出 `daemon.toml` → 前台运行 `./target/debug/visp-daemon --config-dir <dir>` → 看是否立即非零退出并打印期望错误。

- [ ] **c1 基础比例矛盾**（`target_ratio > trigger_ratio`）

  ```bash
  mkdir -p /tmp/visp-acc/neg/c1 && { cat /tmp/visp-acc/neg/base.toml; printf '\n[compaction]\ntarget_ratio = 0.8\ntrigger_ratio = 0.75\n'; } > /tmp/visp-acc/neg/c1/daemon.toml
  ./target/debug/visp-daemon --config-dir /tmp/visp-acc/neg/c1; echo "exit=$?"
  ```
  期望：`exit` 非 0，输出含 `invalid [compaction] ratios`

- [ ] **c2 `in_turn.trigger_ratio` 越界**

  ```bash
  mkdir -p /tmp/visp-acc/neg/c2 && { cat /tmp/visp-acc/neg/base.toml; printf '\n[compaction.in_turn]\ntrigger_ratio = 1.0\n'; } > /tmp/visp-acc/neg/c2/daemon.toml
  ./target/debug/visp-daemon --config-dir /tmp/visp-acc/neg/c2; echo "exit=$?"
  ```
  期望：`exit` 非 0，输出含 `invalid [compaction.in_turn] trigger_ratio`

- [ ] **c3 开启态下 `target_ratio >= in_turn.trigger_ratio`**

  ```bash
  mkdir -p /tmp/visp-acc/neg/c3 && { cat /tmp/visp-acc/neg/base.toml; printf '\n[compaction]\ntarget_ratio = 0.70\n\n[compaction.in_turn]\nenabled = true\ntrigger_ratio = 0.60\n'; } > /tmp/visp-acc/neg/c3/daemon.toml
  ./target/debug/visp-daemon --config-dir /tmp/visp-acc/neg/c3; echo "exit=$?"
  ```
  期望：`exit` 非 0，输出含 `invalid compaction ratio relation`

- [ ] **c4 同样矛盾但 `in_turn.enabled = false`**

  ```bash
  mkdir -p /tmp/visp-acc/neg/c4 && { cat /tmp/visp-acc/neg/base.toml; printf '\n[compaction]\ntarget_ratio = 0.70\n\n[compaction.in_turn]\nenabled = false\ntrigger_ratio = 0.60\n'; } > /tmp/visp-acc/neg/c4/daemon.toml
  ./target/debug/visp-daemon --config-dir /tmp/visp-acc/neg/c4
  ```
  期望：**正常启动**（不退出），按 Ctrl-C 结束。这条是「关闭态允许残留值」的回归保护

- [ ] **c5 摘要模板 user 段缺 `{messages}`**

  ```bash
  cat > /tmp/visp-acc/neg/bad-template.md <<'EOF'
# system
You are a summarizer.

# user
Summarize the conversation.
EOF
  mkdir -p /tmp/visp-acc/neg/c5 && { cat /tmp/visp-acc/neg/base.toml; printf '\n[compaction]\nsummary_template_path = "/tmp/visp-acc/neg/bad-template.md"\n'; } > /tmp/visp-acc/neg/c5/daemon.toml
  ./target/debug/visp-daemon --config-dir /tmp/visp-acc/neg/c5; echo "exit=$?"
  ```
  期望：`exit` 非 0，输出含 `messages`

> 口径：字段越界在**加载期**拒绝；`target_ratio >= trigger_ratio` 只在 `enabled = true` 时校验。

---

## 3. Profile P：剪裁验收

### 3.1 配置

```bash
mkdir -p /tmp/visp-acc/P
cat > /tmp/visp-acc/P/daemon.toml <<'EOF'
[daemon]
listen_addr = "[::1]:51051"
log_level = "debug"

[storage]
path = "/tmp/visp-acc/P/visp.db"

[llm]
default = "Acc/Test"

[[llm.models]]
name = "Test"
provider = "Acc"
protocol = "openai"
wire = "openai"
model = "gpt-4o-mini"
api_key = "dummy-key-for-acceptance"
max_context_tokens = 8000
max_output_tokens = 1024

# ---- Profile P：只测剪裁 ----
[pruning]
enabled = true
safety_margin_tokens = 500
min_reclaim_tokens = 200

[compaction]
enabled = false          # 关掉回合起点压缩
target_ratio = 0.30
trigger_ratio = 0.75

[compaction.in_turn]
enabled = false          # 关掉回合内压缩，否则剪裁轮不到执行
EOF
```

### 3.2 触发线

```
available = max_context_tokens − output_reserve − system_tokens ≈ 8000 − 1024 − 2000 = 4976
触发线   = available + safety_margin_tokens(500) ≈ 5476 tokens
```

单条工具输出在上下文层被截到 8000 字符（≈2000 token），约 3 条满长度工具输出即可越线。以日志 `prompt built ... estimated_tokens` 为准。

### 3.3 启动

```bash
# 终端 1：daemon（前台常驻）
cargo run -p visp-daemon -- --config-dir /tmp/visp-acc/P 2>&1 | tee /tmp/visp-acc/P/daemon.log

# 终端 2：TUI（工作目录 = 仓库根）
VISP_CONFIG_DIR=/tmp/visp-acc/P cargo run -p visp-tui
```

- [ ] **终端 2 必须带 `VISP_CONFIG_DIR`**：TUI 省略 `--addr` 时读该目录 `daemon.toml` 的 `[daemon].listen_addr`（验收配置是 `[::1]:51051`）。不带就连到 `[::1]:50051`，那是你平时 `~/.config/visp` 的 daemon，日志里一条 `pruning` 记录都不会有
- [ ] 也可以用 `--addr` 显式覆盖：`cargo run -p visp-tui -- --addr "[::1]:51051"`
- [ ] **不要用 `&&` 把两条命令串成一行**：daemon 是前台常驻进程，`&&` 后面的 TUI 永远不会启动
- [ ] 端口被占用时 daemon 会直接以非零码退出（日志含 `grpc server error`）

### 3.4 操作

- [ ] 新建会话，发一条让 agent 单回合连续读多个大文件的提示词：

  ```
  依次完整读取这些文件，每个读完不要总结，直接读下一个：
  Cargo.lock、crates/visp-core/src/agent_loop.rs、crates/visp-config/src/config.rs、
  crates/visp-db/src/store.rs、crates/visp-tui/src/app.rs
  ```

- [ ] 回合结束后再发一轮简短提问（如「继续」），让下一轮请求重新构建发送视图（P0-1 的关键：剪裁结果必须在下一轮仍然生效）

### 3.5 断言

```bash
LOG=/tmp/visp-acc/P/daemon.log
DB=/tmp/visp-acc/P/visp.db

# 日志统计
grep -c "pruning writebacks applied to history" "$LOG"
grep -c "in-turn compaction folded" "$LOG"
grep "pruning writebacks applied to history" "$LOG" | tail -10
grep "pruning writebacks applied to history" "$LOG" | grep -v 'delta=-'          # 应为空
grep "prompt built" "$LOG" | tail -10

# 数据库
sqlite3 "$DB" "select count(*) from message where content like '%[Tool output pruned%';"
sqlite3 "$DB" "select max(length(content)) from message;"
```

- [ ] **P-1** 剪裁触发：`grep -c "pruning writebacks applied to history"` ≥ 1
- [ ] **P-2** 回写方向正确：每条剪裁日志 `delta` 为负（`grep -v 'delta=-'` 输出为空）
- [ ] **P-3** 回合内压缩未参与：`grep -c "in-turn compaction folded"` = 0
- [ ] **P-4** 跨请求不回归：剪裁后一轮 `prompt built` 的 `estimated_tokens` 明显低于剪裁前一轮
- [ ] **P-5** DB 未被占位符污染：占位符计数 = 0
- [ ] **P-6** DB 保留原文：`max(length(content))` > 8000
- [ ] **P-7** 索引按会话隔离：开两个会话并发重复 3.4，比对日志 `session_id`，各会话 `delta` 独立、无跨会话串扰

> 口径：剪裁是**内存态真实替换**（发送视图与锚点账本一致），**DB 保留工具执行时原文**。重启 daemon 后从 DB 重载、索引重建、重新剪一次，是设计预期（索引不持久化），不是回归。

---

## 4. Profile C：回合内压缩验收

### 4.1 配置

```bash
mkdir -p /tmp/visp-acc/C
cat > /tmp/visp-acc/C/daemon.toml <<'EOF'
[daemon]
listen_addr = "[::1]:51051"
log_level = "debug"

[storage]
path = "/tmp/visp-acc/C/visp.db"

[llm]
default = "Acc/Test"

[[llm.models]]
name = "Test"
provider = "Acc"
protocol = "openai"
wire = "openai"
model = "gpt-4o-mini"
api_key = "dummy-key-for-acceptance"
max_context_tokens = 8000
max_output_tokens = 1024

# ---- Profile C：只测回合内压缩 ----
[pruning]
enabled = true
safety_margin_tokens = 500
min_reclaim_tokens = 200

[compaction]
enabled = true
trigger_ratio = 0.95     # 抬高，避免回合起点压缩抢跑
target_ratio = 0.30
max_summary_tokens = 600

[compaction.in_turn]
enabled = true
trigger_ratio = 0.60     # 必须 > target_ratio(0.30)
min_iteration = 2
keep_recent_iterations = 1
max_per_turn = 2
max_summary_tokens = 400
failure_cooldown_iterations = 3
apply_to_sub_agents = false
EOF
```

### 4.2 触发线

```
available    ≈ 8000 − 1024 − 2000 = 4976
回合内触发线 = available × trigger_ratio(0.60) ≈ 2986 tokens
```

守卫（任一不满足即不触发，日志 `in-turn compaction not triggered` 打印 `occupied` / `trigger_line`）：

- [ ] `in_turn.enabled = true` 且 compactor 已注入
- [ ] `iteration >= min_iteration(2)`
- [ ] 本回合折叠次数 `< max_per_turn(2)`
- [ ] 不在失败冷却窗口（`failure_cooldown_iterations = 3`）
- [ ] 存在合法切割点（`no eligible cut point` = 被折叠段不足 `keep_recent_iterations`）

折叠只影响**后续请求的发送视图**，不改 `ctx.history`、不落库。

### 4.3 启动

```bash
# 终端 1
cargo run -p visp-daemon -- --config-dir /tmp/visp-acc/C 2>&1 | tee /tmp/visp-acc/C/daemon.log

# 终端 2（必须带 VISP_CONFIG_DIR）
VISP_CONFIG_DIR=/tmp/visp-acc/C cargo run -p visp-tui
```

### 4.4 操作

- [ ] 新建会话，发一条**单回合多迭代**的提示词（关键：不要让它一轮就结束）：

  ```
  逐个完整读取以下文件并逐个复述其结构，每个文件之间不要总结、不要停：
  Cargo.lock、crates/visp-core/src/agent_loop.rs、crates/visp-config/src/config.rs、
  crates/visp-db/src/store.rs、crates/visp-tui/src/app.rs、crates/visp-context/src/engine.rs
  ```

- [ ] 折叠发生后追问被折叠内容（如「你读的第一个文件里 `version` 字段值是什么」），验证摘要保留关键信息

### 4.5 断言

```bash
LOG=/tmp/visp-acc/C/daemon.log
DB=/tmp/visp-acc/C/visp.db

# 日志统计
grep -c "in-turn compaction folded" "$LOG"
grep -c "in-turn compaction failed; cooldown started" "$LOG"
grep "in-turn compaction folded" "$LOG" | tail -10
grep "in-turn compaction folded" "$LOG" | grep -v 'reclaimed_tokens=[1-9]'     # 应为空
grep "in-turn compaction not triggered" "$LOG" | tail -5
grep "in-turn compaction skipped" "$LOG" | tail -5

# 折叠后占用必须下降（输出为空表示全部成立）
grep "in-turn compaction folded" "$LOG" | awk '
  { b=-1; a=-1
    for (i=1;i<=NF;i++) {
      if ($i ~ /^occupied_before=/) { split($i,x,"="); b=x[2] }
      if ($i ~ /^occupied_after=/)  { split($i,x,"="); a=x[2] }
    }
    if (b>=0 && a>=0 && a>=b) print
  }'

# 摘要 token 不超过 400（输出为空表示全部成立）
grep "in-turn compaction folded" "$LOG" | grep -o 'summary_tokens=[0-9]*' | awk -F= '$2>400'

# 数据库
sqlite3 "$DB" "select count(*) from message where content like '%以下是本回合已完成工作的阶段性摘要%';"
sqlite3 "$DB" "select session_id, count(*) from session_checkpoint group by session_id;"
```

- [ ] **C-1** 至少折叠一次：`folded` 计数 ≥ 1
- [ ] **C-2** 正常路径无失败：`failed; cooldown started` 计数 = 0
- [ ] **C-3** 回收量为正：每条折叠日志 `reclaimed_tokens >= 1`
- [ ] **C-4** 折叠后占用下降：上面 awk 输出为空
- [ ] **C-5** 折叠范围限于本回合：`folded` 日志的 `up_to_index`（切割点消息索引）落在本回合内，不越过回合起点
- [ ] **C-6** 摘要预算受控（P1-6）：`summary_tokens` 全部 ≤ 400
- [ ] **C-7** 摘要流式回显：TUI 出现摘要流式输出且归属当前会话（P0-3）；并发版本：两个会话各跑一遍，摘要流不互覆
- [ ] **C-8** 摘要不落库：上面摘要查询 = 0 行
- [ ] **C-9** 不新增 checkpoint：`session_checkpoint` 计数与折叠前一致
- [ ] **C-10** 摘要质量：追问被折叠文件的关键字段回答正确（需真实模型 key）

> Profile C 里剪裁也开着（真实默认配置即如此）。回合内触发线（≈2986）低于剪裁线（≈5476），正常先看到 `folded`；若先出现 `pruning writebacks` 再出现 `folded`，说明单轮输出一次越过剪裁线，属预期内顺序差异，不影响 C-1…C-10 判定。

---

## 5. 交叉断言（两个 profile 都适用）

- [ ] **X-1** 子 agent 不受影响：`apply_to_sub_agents = false` 时 `task` 子 agent 回合内不出现 `in-turn compaction folded`
- [ ] **X-2** 重启后自洽：重启 daemon 继续同一会话，P 重新剪一次（原文从 DB 回来），不报错、占位符不叠加
- [ ] **X-3** 会话删除清理：删除会话后不再出现该 `session_id` 的剪裁/折叠日志（per-session trimmer 随 `delete_session` 清理）
- [ ] **X-4** 关闭态零开销：`[compaction.in_turn] enabled=false` 时日志既无 `not triggered` 也无 `folded`

---

## 6. 故障排查速查

| 现象 | 可能原因 | 处理 |
|---|---|---|
| 日志里没有任何 `pruning` / `folded` | TUI 连到了 50051 上的另一个 daemon | 终端 2 加 `VISP_CONFIG_DIR`，或 `--addr "[::1]:51051"` |
| TUI 没启动 | 用 `&&` 串了 daemon 与 TUI | 分两个终端，或 daemon 用 `&` 后台起 |
| daemon 启动即退（非零码） | 端口被占用 | `lsof -nP -iTCP:51051 -sTCP:LISTEN`，杀掉旧进程或换端口 |
| 折叠数为 0，`occupied` 远低于 `trigger_line` | 上下文没到线 | 加大工具输出，或调小 `max_context_tokens` |
| `skipped: no eligible cut point` | `keep_recent_iterations` 过大 / 单 iteration 太短 | 降 `keep_recent_iterations`，或让单 iteration 产出更多消息 |
| `failed; cooldown started` | 摘要模型调用失败（dummy key / 网络 / 限流） | 换真实 key；确认冷却后本回合不再重试 |
| P 里出现 `folded` | profile 覆盖失效 | 检查 `[compaction.in_turn] enabled=false` 是否被后置配置段覆盖 |
| 剪裁日志出现非负 delta | 占位符比原文长 | 检查占位符文案长度与 `min_reclaim_tokens(200)` 过滤 |

---

## 7. 结果记录

| 项 | 结果 | 备注 |
|---|---|---|
| 门禁（build/clippy/fmt/test） | ☐ 通过 ☐ 失败 | |
| 配置校验 c1…c5 | ☐ 全符合 ☐ 有漏网 | |
| Profile P：P-1…P-7 | ☐ 全通过 ☐ 失败项： | |
| Profile C：C-1…C-10 | ☐ 全通过 ☐ 失败项： | |
| 交叉：X-1…X-4 | ☐ 全通过 ☐ 失败项： | |
| 真实模型复跑（3 次） | ☐ 稳定 ☐ 偶发： | |

**通过标准**：门禁通过 + 配置校验 5 例全符合 + P/C 所有断言通过 + X-1…X-4 通过。
