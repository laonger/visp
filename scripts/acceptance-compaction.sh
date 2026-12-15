#!/usr/bin/env bash
# 允许用 sh 调用：macOS 的 sh 是 bash 3.2 的 POSIX 模式，BASH_SOURCE / 数组等行为不同，
# 统一 re-exec 到 bash，避免 "unbound variable" 之类的假故障。
if [ -z "${BASH_VERSION:-}" ]; then
  exec bash "$0" "$@"
fi

# 上下文压缩验收脚本（剪裁 + 回合内压缩）
#
# 用法：
#   scripts/acceptance-compaction.sh gate
#   scripts/acceptance-compaction.sh env P|C
#   scripts/acceptance-compaction.sh config-check
#   scripts/acceptance-compaction.sh verify P|C <daemon.log>
#   scripts/acceptance-compaction.sh db <visp.db>
#
# 对应文档：docs/plans/2026-12-14-compaction-acceptance-checklist.md

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ACC_DIR="${ACC_DIR:-/tmp/visp-acc}"
DAEMON_BIN="$ROOT/target/debug/visp-daemon"

# 日志文案（与 crates/visp-core/src/agent_loop.rs 保持一致）
LOG_FOLDED="in-turn compaction folded"
LOG_NOT_TRIGGERED="in-turn compaction not triggered"
LOG_NO_CUT="in-turn compaction skipped: no eligible cut point"
LOG_FAILED="in-turn compaction failed; cooldown started"
LOG_PRUNE="pruning writebacks applied to history"

red()   { printf '\033[31m%s\033[0m\n' "$*"; }
green() { printf '\033[32m%s\033[0m\n' "$*"; }
info()  { printf '[%s] %s\n' "$1" "$2"; }

# ---------------------------------------------------------------------------
# 配置模板
# ---------------------------------------------------------------------------

# base_config <dir> <port> <max_context> <max_output>
base_config() {
  local dir="$1" port="$2" max_ctx="$3" max_out="$4"
  cat <<EOF
[daemon]
listen_addr = "[::1]:$port"
log_level = "debug"

[storage]
path = "$dir/visp.db"

[llm]
default = "Acc/Test"

[[llm.models]]
name = "Test"
provider = "Acc"
protocol = "openai"
wire = "openai"
model = "gpt-4o-mini"
api_key = "dummy-key-for-acceptance"
max_context_tokens = $max_ctx
max_output_tokens = $max_out
EOF
}

# gen_profile <P|C> <dir> <port>
gen_profile() {
  local profile="$1" dir="$2" port="$3"
  mkdir -p "$dir"
  local out="$dir/daemon.toml"

  case "$profile" in
    P)
      {
        base_config "$dir" "$port" 8000 1024
        cat <<'EOF'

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
      } > "$out"
      ;;
    C)
      {
        base_config "$dir" "$port" 8000 1024
        cat <<'EOF'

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
      } > "$out"
      ;;
    *)
      red "未知 profile: ${profile}（只支持 P / C）"
      exit 2
      ;;
  esac

  green "已生成 $out"
  cat <<EOF

启动方式（两个终端；daemon 是前台常驻进程，不要用 && 串成一行）：
  终端 1: cargo run -p visp-daemon -- --config-dir $dir 2>&1 | tee $dir/daemon.log
  终端 2: VISP_CONFIG_DIR=$dir cargo run -p visp-tui   # 工作目录必须是 $ROOT

  TUI 省略 --addr 时读 $dir/daemon.toml 的 [daemon].listen_addr（本配置为 $port 端口），
  所以终端 2 必须带 VISP_CONFIG_DIR，否则会连到 50051 上的另一个 daemon。
  端口被占用时 daemon 会直接以非零码退出（日志里有 "grpc server error"）。
  排查：lsof -nP -iTCP:$port -sTCP:LISTEN

跑完后断言：
  scripts/acceptance-compaction.sh verify $profile $dir/daemon.log
  scripts/acceptance-compaction.sh db $dir/visp.db
EOF
}

# ---------------------------------------------------------------------------
# gate：构建 + 静态检查 + 测试
# ---------------------------------------------------------------------------

cmd_gate() {
  cd "$ROOT"
  info 1/4 "cargo build --workspace"
  cargo build --workspace
  info 2/4 "cargo clippy --workspace -- -D warnings"
  cargo clippy --workspace -- -D warnings
  info 3/4 "cargo fmt -- --check"
  cargo fmt -- --check
  info 4/4 "cargo test --workspace -- --test-threads=1"
  # filewatch_integration 计时敏感，必须串行
  cargo test --workspace -- --test-threads=1
  green "gate 全绿"
}

# ---------------------------------------------------------------------------
# config-check：配置校验负例
# ---------------------------------------------------------------------------

# expect_reject <name> <expected-substring> <config-body-file>
expect_reject() {
  local name="$1" expect="$2" cfg="$3"
  local dir="$ACC_DIR/neg/$name"
  mkdir -p "$dir"
  cp "$cfg" "$dir/daemon.toml"

  # 后台启动，3 秒后看是否还活着
  "$DAEMON_BIN" --config-dir "$dir" >"$dir/out.log" 2>&1 &
  local pid=$!
  sleep 3
  if kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    red "FAIL [$name] 期望拒绝启动，实际启动成功"
    return 1
  fi
  wait "$pid" 2>/dev/null || true

  if grep -qF "$expect" "$dir/out.log"; then
    green "PASS [$name] 命中错误: $expect"
  else
    red "FAIL [$name] 未命中 '$expect'，实际输出："
    sed 's/^/    /' "$dir/out.log"
    return 1
  fi
}

# expect_start <name> <config-body-file>
expect_start() {
  local name="$1" cfg="$2"
  local dir="$ACC_DIR/neg/$name"
  mkdir -p "$dir"
  cp "$cfg" "$dir/daemon.toml"

  "$DAEMON_BIN" --config-dir "$dir" >"$dir/out.log" 2>&1 &
  local pid=$!
  sleep 3
  if kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    green "PASS [$name] 正常启动"
  else
    wait "$pid" 2>/dev/null || true
    red "FAIL [$name] 期望正常启动，实际退出："
    sed 's/^/    /' "$dir/out.log"
    return 1
  fi
}

cmd_config_check() {
  cd "$ROOT"
  if [[ ! -x "$DAEMON_BIN" ]]; then
    info build "构建 visp-daemon"
    cargo build -p visp-daemon
  fi
  mkdir -p "$ACC_DIR/neg"
  local tmp="$ACC_DIR/neg/base.toml"
  base_config "$ACC_DIR/neg" 51101 8000 1024 > "$tmp"

  local fails=0

  # 1) target_ratio >= trigger_ratio（基础比例，无条件校验）
  { cat "$tmp"; printf '\n[compaction]\ntarget_ratio = 0.8\ntrigger_ratio = 0.75\n'; } \
    > "$ACC_DIR/neg/c1.toml"
  expect_reject c1_bad_base_ratio "invalid [compaction] ratios" "$ACC_DIR/neg/c1.toml" || fails=$((fails+1))

  # 2) in_turn.trigger_ratio 越界
  { cat "$tmp"; printf '\n[compaction.in_turn]\ntrigger_ratio = 1.0\n'; } \
    > "$ACC_DIR/neg/c2.toml"
  expect_reject c2_bad_in_turn_ratio "invalid [compaction.in_turn] trigger_ratio" "$ACC_DIR/neg/c2.toml" || fails=$((fails+1))

  # 3) in_turn 开启且 target_ratio >= in_turn.trigger_ratio
  { cat "$tmp"; printf '\n[compaction]\ntarget_ratio = 0.70\n\n[compaction.in_turn]\nenabled = true\ntrigger_ratio = 0.60\n'; } \
    > "$ACC_DIR/neg/c3.toml"
  expect_reject c3_relation_when_enabled "invalid compaction ratio relation" "$ACC_DIR/neg/c3.toml" || fails=$((fails+1))

  # 4) 同样矛盾但 in_turn 关闭 → 必须正常启动
  { cat "$tmp"; printf '\n[compaction]\ntarget_ratio = 0.70\n\n[compaction.in_turn]\nenabled = false\ntrigger_ratio = 0.60\n'; } \
    > "$ACC_DIR/neg/c4.toml"
  expect_start c4_relation_ignored_when_disabled "$ACC_DIR/neg/c4.toml" || fails=$((fails+1))

  # 5) 摘要模板 user 段缺少 {messages}
  local tpl="$ACC_DIR/neg/bad-template.md"
  cat > "$tpl" <<'EOF'
# system
You are a summarizer.

# user
Summarize the conversation.
EOF
  { cat "$tmp"; printf '\n[compaction]\nsummary_template_path = "%s"\n' "$tpl"; } > "$ACC_DIR/neg/c5.toml"
  expect_reject c5_template_missing_messages "messages" "$ACC_DIR/neg/c5.toml" || fails=$((fails+1))

  if [[ $fails -eq 0 ]]; then
    green "config-check 全部通过"
  else
    red "config-check 有 $fails 条失败"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# verify：日志断言
# ---------------------------------------------------------------------------

cmd_verify() {
  local profile="${1:-}" log="${2:-}"
  if [[ -z "$profile" || -z "$log" ]]; then
    red "用法: $0 verify P|C <daemon.log>"
    exit 2
  fi
  if [[ ! -f "$log" ]]; then
    red "日志不存在: $log"
    exit 2
  fi

  local folded prunes failed no_cut
  folded=$(grep -cF "$LOG_FOLDED" "$log" || true)
  prunes=$(grep -cF "$LOG_PRUNE" "$log" || true)
  failed=$(grep -cF "$LOG_FAILED" "$log" || true)
  no_cut=$(grep -cF "$LOG_NO_CUT" "$log" || true)

  echo "== 日志统计 ($log) =="
  printf '  %-42s %s\n' "in-turn folded"            "$folded"
  printf '  %-42s %s\n' "pruning writebacks"        "$prunes"
  printf '  %-42s %s\n' "in-turn failed"            "$failed"
  printf '  %-42s %s\n' "no eligible cut point"     "$no_cut"
  echo

  local fails=0
  # assert <desc> <test 表达式...>：失败不中断（set -e 下必须用 if）
  assert() {
    local desc="$1"; shift
    if test "$@"; then green "PASS $desc"; else red "FAIL $desc"; fails=$((fails+1)); fi
  }

  case "$profile" in
    P)
      assert "P: 未发生回合内折叠（应为 0）" "$folded" -eq 0
      assert "P: 至少一次剪裁回写（应 >= 1）" "$prunes" -ge 1
      ;;
    C)
      assert "C: 至少一次回合内折叠（应 >= 1）" "$folded" -ge 1
      assert "C: 正常路径无折叠失败（应为 0）" "$failed" -eq 0
      ;;
    *)
      red "未知 profile: $profile"; exit 2 ;;
  esac

  # 剪裁回写的 delta 必须为负（净回收）；折叠的 reclaimed_tokens 必须为正
  local bad_prune bad_fold
  bad_prune=$(grep -F "$LOG_PRUNE" "$log" | grep -vc 'delta=-' || true)
  bad_fold=$(grep -F "$LOG_FOLDED" "$log" | grep -vc 'reclaimed_tokens=[1-9]' || true)
  assert "剪裁日志 delta 全为负（异常行: ${bad_prune:-0}）" "${bad_prune:-0}" -eq 0
  assert "折叠日志 reclaimed_tokens 全为正（异常行: ${bad_fold:-0}）" "${bad_fold:-0}" -eq 0

  # 折叠后占用必须下降：occupied_after < occupied_before（逐行判定）
  local bad_occ
  bad_occ=$(grep -F "$LOG_FOLDED" "$log" | awk '
    { before = -1; after = -1
      for (i = 1; i <= NF; i++) {
        if ($i ~ /^occupied_before=/) { split($i, a, "="); before = a[2] }
        if ($i ~ /^occupied_after=/)  { split($i, a, "="); after  = a[2] }
      }
      if (before >= 0 && after >= 0 && after >= before) print
    }' | wc -l | tr -d ' ')
  assert "折叠后占用下降（异常行: ${bad_occ:-0}）" "${bad_occ:-0}" -eq 0

  # 摘要预算：summary_tokens 不得超过 max_summary_tokens（默认 400，可用 ACC_MAX_SUMMARY 覆盖）
  local max_summary bad_sum
  max_summary="${ACC_MAX_SUMMARY:-400}"
  bad_sum=$(grep -F "$LOG_FOLDED" "$log" | grep -o 'summary_tokens=[0-9]*' | awk -F= -v lim="$max_summary" '$2 > lim' | wc -l | tr -d ' ')
  assert "摘要 token 不超过 ${max_summary}（异常行: ${bad_sum:-0}）" "${bad_sum:-0}" -eq 0

  echo
  echo "== 关键日志片段 =="
  grep -E "$LOG_FOLDED|$LOG_PRUNE|$LOG_FAILED|$LOG_NO_CUT" "$log" | tail -20 | sed 's/^/  /' || true

  if [[ $fails -eq 0 ]]; then
    green "verify 通过"
  else
    red "verify 有 $fails 条不通过"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# db：数据库断言
# ---------------------------------------------------------------------------

cmd_db() {
  local db="${1:-}"
  if [[ -z "$db" || ! -f "$db" ]]; then
    red "用法: $0 db <visp.db>（文件不存在: ${db:-未指定}）"
    exit 2
  fi
  if ! command -v sqlite3 >/dev/null 2>&1; then
    red "需要 sqlite3"
    exit 2
  fi

  echo "== 表结构 =="
  sqlite3 "$db" ".tables"
  echo
  echo "== 会话 =="
  sqlite3 -header -column "$db" \
    "select id, substr(created_at,1,19) as created, (select count(*) from message m where m.session_id=s.id) as msgs from session s order by created_at desc limit 5;" 2>/dev/null || true
  echo
  echo "== 回合内摘要是否落库（应为 0 行） =="
  sqlite3 -header -column "$db" \
    "select count(*) as hit from message where content like '%[In-turn summary]%' or content like '%回合内摘要%';" 2>/dev/null || true
  echo
  echo "== checkpoint（回合内压缩不应新增） =="
  sqlite3 -header -column "$db" \
    "select session_id, count(*) as n from session_checkpoint group by session_id order by n desc limit 5;" 2>/dev/null || true
  echo
  echo "== 剪裁占位符是否落库（应为 0 行：DB 存原文） =="
  sqlite3 -header -column "$db" \
    "select count(*) as hit from message where content like '%[Tool output pruned%';"
  echo
  echo "== 原文保留长度（应 > 8000，说明落库的是原始工具输出） =="
  sqlite3 -header -column "$db" \
    "select max(length(content)) as max_len from message;" 2>/dev/null || true
}

# ---------------------------------------------------------------------------

case "${1:-}" in
  gate)         cmd_gate ;;
  env)
    case "${2:-}" in
      P|C) gen_profile "$2" "$ACC_DIR/$2" 51051 ;;
      *)   red "用法: $0 env P|C（P=只测剪裁，C=只测回合内压缩）"; exit 2 ;;
    esac ;;
  config-check) cmd_config_check ;;
  verify)       cmd_verify "${2:-}" "${3:-}" ;;
  db)           cmd_db "${2:-}" ;;
  *)
    cat <<EOF
用法:
  $0 gate                              构建 + clippy + fmt + 全部测试
  $0 env P|C                           生成验收配置（$ACC_DIR/<profile>/daemon.toml）
  $0 config-check                      配置校验（4 条必须拒绝 + 1 条必须启动）
  $0 verify P|C <daemon.log>           日志断言
  $0 db <visp.db>                      数据库断言
EOF
    exit 2 ;;
esac
