# bash 工具审批误触发修复设计

日期：2026-11-18 ｜ 状态：定稿（反思两轮，10 项问题全部处理）

## 1. 目标

修复 bash 工具审批弹窗的误触发：**只读命令因 `2>/dev/null` 被判定为"重定向到系统关键路径"而弹出审批**（已实证，见 `bash.rs:128-141`）。同时收敛同类子串误伤，保持真实危险命令的拦截能力不变。

一句话：**审批判定从"整条命令包含危险子串"改为"危险语义出现在正确的语法位置"**。

## 2. 现状与问题清单

`Bash::is_destructive_command`（`crates/visp-tools/src/bash.rs:94-152`）当前三层判定，均为子串匹配：

| 判定层 | 现状 | 已实证/推演的误伤 |
|---|---|---|
| 中部危险词 `mid_patterns` | `" rm "`、`" del "`、`" clean "` 等在**任意位置**命中即危险 | `grep -rn "del " src/`、`rg "clean"`、路径含空格且含这些词（`cat "my del file.txt"`） |
| 开头危险词 `start_patterns` | trim 后以 `rm `/`dd `/`format ` 开头 | 基本无误伤（命令动词位置），但 `dd`/`format` 作为参数词时仍可能误伤 |
| 重定向检查 | `lower.contains(">")` 且 `lower.contains("/dev/")` 等系统路径，**两个条件无关联** | **主 bug**：`2>/dev/null`（最常用的 stderr 抑制写法）命中，任何只读命令都弹审批 |

另：`contains_approval_required_command`（ssh/scp/rsync）已用词边界匹配（`is_command_word`，`bash.rs:503`），无误伤实证，本次不动。

## 3. 设计原则

1. **语义位置匹配**：危险词必须出现在"命令动词位置"（命令开头、`&&`/`;`/`|`/换行之后）才算危险；出现在 grep 模式、路径、引号字符串内不算。
2. **重定向目标判定**：提取每个重定向的**目标 token** 单独判定，不再看整条命令是否包含系统路径。
3. **保守放行白名单**：`/dev/null` 显式放行；无法解析的重定向目标按现状保守处理（视为危险）。
4. **不扩大拦截面**：本次只修误伤，不新增危险词；行为变化方向是"少弹窗"，不是"多弹窗"。

## 4. 模块划分

仅涉及 `crates/visp-tools` 一个 crate：

| 模块 | 职责变化 |
|---|---|
| `bash.rs` — `is_destructive_command` | 重写三段判定逻辑（见 §5） |
| `bash.rs` — 新增内部辅助 | 命令分词/分段工具函数：命令段切分、重定向目标提取（私有函数，不进公共 API） |
| `bash_tests.rs` | 新增误伤回归用例组 + 现有危险用例保持通过 |
| `agent_loop.rs` / `session.rs` / TUI | **不改动**。审批链路（`requires_approval_for` → 弹窗 → 记忆）不变 |

## 5. 判定逻辑设计（描述性，不含实现）

### 5.1 命令分段

将命令字符串按 shell 逻辑边界切成"命令段"序列，边界为：

- 逻辑连接符：`&&`、`||`、`;`、`|`、`|&`、换行
- **执行点边界**（内容视为新命令段，否则命令替换内的危险命令会漏检，而现行可拦住）：
  `$( `、`(`、`{`、反引号，以及 find 的 `-exec`/`-execdir` 之后的 token
- **不**在引号字符串内部切分（引号内容整体属于所在段，先做引号感知的扫描）
- `[[ ... ]]` 与 `(( ... ))` 的内容**整体按引号语义处理**（不扫描内部）：
  其中的 `>` 是比较运算符而非重定向，若按 §5.3 判定会因变量目标保守拦截
  而新引入误伤（现行不弹）。实现上与引号扫描同一机制（开括号→闭括号配对）
- **heredoc 正文按数据语义处理**（不扫描内部）：扫描到 `<<`/`<<-`/`<<<` 时
  引号感知地提取定界符（如 `EOF`），跳过正文直到定界符行。否则写含 `rm` 行的
  脚本文件（模型写部署/清理脚本的常规手段）会因行首动词误伤弹审批
  （现行 `\nrm ` mid_pattern 同样误伤，属本次修复目标内的残留）

每个命令段内，取段首第一个空白前的 token 作为"候选命令动词"，判定方式与现有 `is_command_word` 同思路（词边界）。

### 5.2 危险动词表（复用现有词表，位置收紧）

- 动词表沿用现有 `mid_patterns`/`start_patterns` 的词集合（rm、rmdir、del、rd、clean、cleanup、truncate、dd、format、mkfs），**不增不减**
- 判定规则改为：危险词命中**任一命令段的段首动词位置**（含段首短选项如 `rm -rf` 的形态）
- grep/rg/sed/awk 的模式参数、引号内字符串、路径 token 中的这些词不再触发
- `mkfs.*`（mkfs.ext4）保留：段首动词前缀匹配

**前缀跳过规则**：段首动词判定需跳过命令包装前缀，否则 `sudo rm -rf x`、`env FOO=1 rm`、`nice -n 5 rm` 等会漏检（现行可拦住，属拦截回归）：

- 固定前缀词表：sudo、doas、env、nice、time、timeout、nohup、stdbuf、setsid、command、exec、builtin（有限且稳定的 POSIX/GNU 惯用包装命令）
- 跳过时连同前缀词的参数一起跳过（如 `nice -n 5`、`timeout 10`），直到命中真正的命令动词
- `KEY=VALUE` 形态的环境赋值前缀同样跳过
- 表外前缀**不跳过**（保守方向：宁可漏检罕见 wrapper 场景，`is_blocked` 硬黑名单仍兜底）

### 5.3 重定向目标判定（主修复）

对每个重定向操作符（`>`、`>>`、`N>`、`N>>`、`&>`）：

1. 引号感知地提取其后的**目标 token**（去引号；`2>/dev/null` 的目标是 `/dev/null`；
   引号内的 `>` 不是重定向符，不参与提取）
2. 目标为 fd 复制（`&` 后随纯数字或 `-`，如 `2>&1`、`>&2`、`>&-`）→ 一律放行，
   作为独立条款显式保证，不依赖"相对路径放行"的巧合
3. 目标为 `/dev/null` → 放行（最常见无害写法）
4. 目标以系统关键路径开头（沿用现有 sys_paths 列表：`/etc/ /usr/ /bin/ /sbin/ /var/ /root/ /boot/ /dev/ /proc/ /sys/`）→ 危险
5. 目标为变量（`$VAR`、`$(...)`、反引号）或无法解析 → **保守判危险**（维持现有拦截倾向）
6. 目标为相对路径或用户目录 → 放行（现状语义：写项目内文件不审批）

注意：`2>&1`、`>/dev/null 2>&1`、`cmd > out.log 2>/dev/null` 均应放行；`echo x > /etc/hosts`、`cmd 2>/var/log/x` 应拦截。

### 5.4 与 `is_blocked` 黑名单的关系

不变。`is_blocked` 是硬拒绝（工具直接报错），本次不动其词表与匹配方式；仅 `requires_approval_for` 的判定收紧。

## 6. 核心数据流（不变，仅判定函数内部变化）

```
LLM 工具调用 bash(command)
  → agent_loop: check_permission（静态闸门，不变）
  → agent_loop: requires_approval_for(args)
      → Bash::is_destructive_command(cmd)        ← 本次重写
      → Bash::contains_approval_required_command(cmd)  ← 不变
  → 命中 → 弹窗（不变） / 未命中 → 直接执行（不变）
```

## 7. 测试设计

新增回归用例组（`bash_tests.rs`），覆盖三类：

**A. 主 bug 回归（必须全放行）**
- `ls <proj>/src/openai/ 2>/dev/null`
- `ls -la "<dir>" 2>/dev/null || find "<dir>" -type d`
- `cat foo > /dev/null`、`cmd > out.log 2>/dev/null`、`cmd 2>&1 | head`

**B. 真实危险（必须全拦截）**
- `echo x > /etc/hosts`、`cmd 2>/var/log/x`、`dd if=/dev/zero of=/dev/sda`
- `rm -rf /tmp/x`、`x && rm -rf y`、`git clean -fd`
- `sudo rm -rf x`、`env FOO=1 rm -rf x`（前缀跳过规则回归用例）
- `echo $(rm -rf x)`、`find . -name "*.log" -exec rm -rf {} \;`（执行点边界回归用例）
- 注：`echo x | sudo tee /etc/hosts` 属 `is_blocked` 硬黑名单范畴（sudo 直接报错，
  走不到审批层），不放入本组；无 sudo 的 `tee /etc/hosts`、`cp/mv/install`
  直写系统路径**审批层不拦**（见 §9 已知边界，与现状一致）

**C. 误伤收敛（新放行）**
- `grep -rn "del " src/`、`rg "clean"`、`cat "my del file.txt"`
- `sed -n '1,10p' file`、`find . -name "*format*"`

**D. 保守边界（拦截）**
- `cmd > $UNSET_VAR`、`cmd > $(compute_target)`

现有测试全部保持通过（已核对 `bash_tests.rs:94-192` 全部现有断言与新语义兼容：`rm` 开头/中部/换行后、`dd`、`mkfs.ext4`、`> /etc/passwd`、`> /tmp` 放行、`cat /etc/passwd` 放行、ssh/scp 审批，零修改）。

## 8. 不做什么

- 不改 `is_blocked` 黑名单及其匹配方式
- 不改 ssh/scp/rsync 审批逻辑
- 不改 `bash_confirm_mode`、审批记忆、TUI 弹窗交互
- 不引入 shell 语法完整解析器（不做引号嵌套/heredoc 完整建模；引号感知扫描按"成对引号内不切分"的简化规则）
- 不改 `read_file`（本就无审批路径）

## 9. 风险与边界情况

| 风险 | 对策 |
|---|---|
| 简化引号扫描漏掉转义引号（`\"`） | 极端场景；漏判时倾向"段切分过多"→ 更接近现状行为，不放大危险 |
| **非重定向的系统路径写入不拦**：无 sudo 的 `tee /etc/hosts`、`cp/mv/install` 直写系统路径，审批层不检测（现行同样不拦，非回归） | 已知边界，显式接受。防护依赖 `is_blocked` 硬黑名单（用户可在 daemon.toml 自行加词）与用户监督；完整写入防护是独立课题，不在本次范围 |
| 目标 token 解析失败 | 保守判危险（宁弹窗不放过） |
| heredoc 定界符未闭合（命令本身在 bash 中会报错不执行） | 保守判危险（宁弹窗不放过），与整体保守原则一致 |
| 用户依赖旧误伤行为做"确认" | 无此依赖的合理场景；行为变化在测试用例中显式声明 |

## 10. 验收标准

1. 日志实证的两条命令（`ls ... 2>/dev/null`、`ls -la ... 2>/dev/null || find ...`）不再弹审批
2. §7 B/D 组用例全部拦截，A/C 组全部放行
3. `cargo test -p visp-tools` 全绿；`cargo clippy` 无新告警
4. `agent_loop.rs` 及审批链路零改动（diff 不涉及）
