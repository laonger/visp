# visp 工作计划：bash 工具审批误触发修复

日期：2026-11-19 ｜ 输入设计：`docs/design/2026-11-18-visp-design-bash-approval-false-positive.md`（定稿）｜ 状态：待审

## 概述

按定稿设计重写 `Bash::is_destructive_command` 的判定逻辑：从"整条命令包含危险子串"改为"危险语义出现在正确的语法位置"。全部改动集中在 `crates/visp-tools` 的 `bash.rs` + `bash_tests.rs`，审批链路（agent_loop/session/TUI）零改动。单文件改动，无并行 Wave，所有子步骤串行（同一文件，避免写冲突）。

## 步骤 1：扫描基础设施与判定重写

### 1a：数据区扫描器（引号 / `[[ ]]` / `(( ))` / heredoc）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| A1 | `echo "a > b" > file` | 引号内 `>` 不算重定向符 |
| A2 | `grep -rn "del " src/` | 引号内危险词不算动词 |
| A3 | `[[ "$a" > "$b" ]] && echo ok` | `[[ ]]` 内容整体跳过 |
| A4 | `(( count > 3 )) && do_x` | `(( ))` 内容整体跳过 |
| A5 | `cat > s.sh << 'EOF'\nrm -rf x\nEOF` | heredoc 正文跳过 |
| A6 | `cat << EOF\nrm -rf x`（未闭合） | 未闭合 heredoc → 保守判危险 |
| A7 | `cat "my \"del\" file.txt"` | 转义引号不破坏扫描 |

#### 🟢 绿 — 实现
新增私有扫描函数：单遍字符扫描，输出"哪些区间是数据区（不参与动词/重定向判定）"。处理：成对单/双引号（含 `\"` 转义）、`[[ ]]`/`(( ))` 配对、`<<`/`<<-`/`<<<` 定界符提取与正文跳过、未闭合 heredoc 返回保守信号。纯函数，无状态。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-tools bash` && `cargo clippy -p visp-tools`

#### 📦 提交
`feat(tools): quote/heredoc/bracket data-region scanner for bash approval check`

### 1b：命令段切分（逻辑边界 + 执行点边界）

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| B1 | `echo hello && rm -rf /` | `&&` 后为新段（现有用例保持） |
| B2 | `echo hello\nrm -rf /` | 换行分段（现有用例保持） |
| B3 | `echo $(rm -rf x)` | `$(` 内容为新段 |
| B4 | `` tar cf b.tar `rm -rf x` `` | 反引号内容为新段 |
| B5 | `find . -name "*.log" -exec rm -rf {} \;` | `-exec` 后为新段 |
| B6 | `echo {a..z}` | `{` 边界不误伤普通大括号展开 |

#### 🟢 绿 — 实现
段切分函数：以 `&&`/`||`/`;`/`|`/`|&`/换行/`$( `/`(`/`{`/反引号/`-exec`/`-execdir` 为边界切出命令段；1a 的数据区整体归属所在段、不切分。

#### 🧪 测试 → 🔍 类型检查
同 1a

#### 📦 提交
`feat(tools): command segment splitting with execution-point boundaries`

### 1c：段首动词判定 + 前缀跳过

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| C1 | `rm -rf /tmp/x` | 段首动词命中（现有用例保持） |
| C2 | `sudo rm -rf x` | 前缀跳过后命中 |
| C3 | `env FOO=1 rm -rf x` / `FOO=1 rm -rf x` | env 赋值前缀跳过后命中 |
| C4 | `nice -n 5 rm -rf x` / `timeout 10 rm -rf x` | 前缀词连同参数跳过 |
| C5 | `grep -rn "del " src/` / `rg "clean"` | 非动词位置不再命中 |
| C6 | `mkfs.ext4 /dev/sdb1` | 段首前缀匹配保持（现有用例） |
| C7 | `echo foorm` / `echo transform_data` | 词边界不误伤（现有用例保持） |

#### 🟢 绿 — 实现
动词判定函数：对每个段，跳过前缀词表（sudo/doas/env/nice/time/timeout/nohup/stdbuf/setsid/command/exec/builtin）及其参数与 `KEY=VALUE` 赋值，命中危险词表（沿用现有词集，不增不减）即判危险。

#### 🧪 测试 → 🔍 类型检查
同 1a

#### 📦 提交
`feat(tools): segment-start verb detection with command prefix skipping`

### 1d：重定向目标判定

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| D1 | `ls <proj>/src/openai/ 2>/dev/null` | **主 bug 回归**：放行 |
| D2 | `ls -la "<dir>" 2>/dev/null \|\| find "<dir>" -type d` | **主 bug 回归**：放行 |
| D3 | `cat foo > /dev/null` / `cmd > out.log 2>/dev/null` / `cmd 2>&1 \| head` | 常见无害组合放行 |
| D4 | `echo x > /etc/hosts` / `cmd 2>/var/log/x` / `> /etc/passwd` | 系统路径目标拦截（现有用例保持） |
| D5 | `cmd > $UNSET_VAR` / `cmd > $(compute_target)` | 变量/命令替换目标保守拦截 |
| D6 | `cmd &> /etc/hosts` | `&>` 操作符目标判定 |
| D7 | `cat > /tmp/t.mjs` / `echo x > js/main.js` / `echo hi > ~/notes.txt` | 项目/用户目录放行（现有用例保持） |

#### 🟢 绿 — 实现
重定向提取函数：引号感知地找出每个 `>`/`>>`/`N>`/`N>>`/`&>` 操作符，提取目标 token（去引号），按设计 §5.3 六条规则判定（fd 复制放行 → `/dev/null` 放行 → 系统路径拦截 → 变量/解析失败保守拦截 → 相对路径放行）。

#### 🧪 测试 → 🔍 类型检查
同 1a

#### 📦 提交
`feat(tools): redirect target extraction for bash approval check`

### 1e：组装 `is_destructive_command` + 全量回归

#### 🔴 红 — 测试
| # | 测试用例 | 简明描述 |
|---|---|---|
| E1 | 设计 §7 A/B/C/D 四组用例全集 | 组装后端到端断言 |
| E2 | `bash_tests.rs:94-192` 现有断言 | 全部保持通过（零修改验证） |
| E3 | `dd if=/dev/zero of=/dev/sda bs=1M` | 段首动词 + 无重定向路径 |

#### 🟢 绿 — 实现
`is_destructive_command` 重写为：数据区扫描（1a）→ 段切分（1b）→ 任一段动词命中（1c）或任一重定向目标危险（1d）→ true。删除旧 `mid_patterns`/`start_patterns`/粗粒度 `contains(">")` 逻辑。`contains_approval_required_command`、`is_blocked` 不动。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-tools` && `cargo clippy -p visp-tools` && `cargo build`

#### ♻️ 重构
扫描器函数若出现重复模式（引号跳过/词边界），合并为共用辅助；保持全部为私有函数。

#### 📦 提交
`refactor(tools): rewrite is_destructive_command with position-aware semantics`

## Wave 并行策略

### Wave 1：全部串行（1 个任务，同一文件不可并行）
任务 A: 1a → 1b → 1c → 1d → 1e

## 依赖关系总览

```
1a 数据区扫描器 ──┬──> 1b 段切分 ──> 1c 动词判定 ──┐
                  └────────────────> 1d 重定向判定 ──┴──> 1e 组装+回归
```
（1d 只依赖 1a 的数据区信息；1b/1c 串行因同文件，逻辑上 1c 依赖 1b 输出）

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|---|---|---|---|---|
| 1 | 1 | visp-tools/bash.rs | 1a-1e | 7+6+7+7+3 ≈ 30（含现有断言回归） |

## 备注

- 每个子步骤一个 commit，1a-1d 期间旧 `is_destructive_command` 保持原样可用（新函数并行存在），1e 才切换调用点——保证每个 commit 可编译、测试全绿
- 验收标准见设计 §10；两条日志实证命令（D1/D2）为最终验收用例
- 已知边界（tee/cp/mv 直写系统路径不拦等）见设计 §9，不在本次范围
