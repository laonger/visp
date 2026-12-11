# Coding Agent 上下文压缩

Claude Code、Codex、OpenCode V2 的机制、取舍与设计方案

调研基线为三个本地 checkout，分别是 Claude Code `2bc9f90`、Codex `58c1525`、OpenCode `65d023de`。Codex 和 OpenCode 的细节来自源码静态核对。Claude Code 的本地目录缺少核心引擎源码，本文用官方文档和本地更新日志说明可确认的行为。具体部署可能受版本、模型、provider 和功能开关影响。本文没有横向实测摘要质量、耗时或费用。

## 1. Claude Code

### 触发时机、压缩方法与提示词

| 问题 | 机制 |
|---|---|
| 何时触发 | 自动阈值按模型和部署决定。很多原生 1M 窗口模型在约 400K tokens 自动压缩，存在配置和运行场景例外。支持 `/compact` 和 `/rewind` 中的部分摘要，也有 API 超限后恢复路径 |
| 空闲路径 | 本地日志记录终端的示例条件为 200K 以上的会话空闲约 54 分钟，利用提示缓存到期前的时间生成摘要 |
| 如何替换 | 生成结构化摘要，从当前环境重新组装工作上下文。根目录规则、auto memory、计划文件可重载。正在运行的后台任务以提醒方式进入上下文 |
| 文件和 skill | 最多重读 5 个近期读过或编辑过的文件，单文件超过 5,000 tokens 时保留路径。调用过的 skill 正文每项最多 5,000 tokens、合计 25,000 tokens，总预算不足时先去掉最早调用的 |
| 提示词 | 可用 `/compact 保留根因、修改位置和未跑测试` 指定重点，也可以在 `CLAUDE.md` 写 `Compact Instructions`。公开资料确认摘要着重用户请求和关键代码。完整内置模板、固定章节和精确切分线没有源码证据 |

从磁盘恢复规则、计划和文件，是**压缩后重新为模型提供当前工作资料**。例如摘要保存“已改登录逻辑，测试待跑”，新请求可以重新读到当前版本的规则和文件。Claude Code 也有自己的会话保存和 resume 能力。

出处：[阈值配置](https://code.claude.com/docs/en/model-config#default-auto-compact-thresholds) · [压缩后保留内容](https://code.claude.com/docs/en/context-window#what-survives-compaction) · [指定摘要重点](https://code.claude.com/docs/en/how-claude-code-works#when-context-fills-up) · [空闲压缩记录](/Users/laonger/Documents/Work/self/coding_agent/claude-code/CHANGELOG.md:3969)

### 优缺点与可借鉴机制

- **优点**。从磁盘重载可再取得的信息，减轻摘要复述规则和当前代码状态的负担。手动指定摘要重点适合复杂任务。
- **代价**。重新加载的规则、skills 和文件会再次占用窗口。最近修改的文件容易被选中，较早读过却仍关键的接口契约可能只剩摘要里的引用。临时用户约束仍依赖摘要质量。
- **可借鉴**。让规则从磁盘重读，任务状态从运行时读取，摘要记录用户决定、工作进展以及需要重开的文件和理由。

## 2. Codex

### 触发时机、压缩方法与提示词

- **触发时机**。模型自动阈值计算以解析后的窗口 90% 为上限，可配置更低值。运行时还检查实际可用上下文和配置的计量范围。回合开始前可以先压缩。回合中，如果模型返回后仍需继续采样，可以在下一步前压缩。另有单独配置的回合结束阈值，默认 0。切换到较小窗口且超出目标预算，或压缩兼容性变更时，可先由旧模型压缩。支持手动压缩。异步路径在该 checkout 默认关闭。
- **本地文本路径**。请求模型生成摘要，按约 **20,000 估算 tokens** 的普通用户消息预算从新到旧保留用户输入，另有显式保留项。重建当前环境上下文，持久化 `replacement_history`。本地摘要请求超限时可以从最旧历史开始移除再试。
- **Remote v2 路径**。provider 支持时，在请求中使用协议级 `CompactionTrigger`，安装服务端返回的压缩项。异步路径先处理历史前缀，安装时校验快照并保留期间新增的历史。服务端内部提示词无法从客户端核实。
- **本地默认提示词的内容**。要求给下一个模型一份简洁、结构化的交接摘要，覆盖当前进展与重要决定、关键上下文及约束或用户偏好、剩余工作及明确下一步、恢复工作所需的数据和引用。没有强制 Markdown 标题列表。客户端可通过 `compact_prompt` 覆盖本地模板。

持久化后的恢复，是**重新打开同一个会话时加载压缩后的历史，再接上之后的消息**。后续可以直接接回上次压缩结果，省去从旧会话重新生成摘要。

源码：[阈值计算](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/protocol/src/openai_models.rs:584) · [触发和分流](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/core/src/session/turn.rs:1785) · [保留用户消息](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/core/src/compact.rs:735) · [本地提示词原文](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/prompts/templates/compact/prompt.md) · [远端触发](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/core/src/compact_remote_v2_attempt.rs:247) · [恢复测试](/Users/laonger/Documents/Work/self/coding_agent/codex/codex-rs/core/src/session/compaction_replay_tests.rs:30)

### 优缺点与可借鉴机制

- **优点**。替换历史持久化，恢复语义清楚。独立的用户消息预算能保留部分原始措辞。
- **代价**。持久化替换历史有存储和兼容成本。远端压缩的内部取舍较难检查。本地摘要提示词简洁，但输出结构的可测试性较弱。
- **可借鉴**。把压缩视为一次正式的会话状态更新。保存完整的压缩边界，重启能重放，新消息只出现一次。

## 3. OpenCode V2

### 触发时机、压缩方法与提示词

| 问题 | V2 实现 |
|---|---|
| 何时触发 | 正常模型请求前检查，窗口取输入上限和上下文上限中较小的已知值。默认留 15%，窗口至少 32K 时留至少 16K，128K 窗口示例约在 108.8K 触发 |
| 手动和兜底 | 支持手动压缩。启用自动功能时，正常请求被 provider 判定上下文过长，可以压缩后重试一次 |
| 提前生成 | 默认启用后台文本摘要，通常距阈值约 60K tokens 开始，小窗口缩短提前量。复用缓存前缀，摘要暂存在内存。达到阈值再安装，并接上新增后缀 |
| 后台回退 | 前缀改变，或后缀长到约为触发预算的 40% 时，回到常规摘要。后台仍在生成时，达到阈值可能需要等待 |
| 文本产物 | 结构化摘要和近期消息起点 `keepID`。默认近期预算约 15K tokens，从数据库取消息并转成回顾文本。旧消息继续留在数据库 |
| 摘要请求超限 | 可退为文本 transcript，从较早交流开始逐级截短工具输出、移除输出、仅留用户文本、略去整段。最新交流可缩短 |
| Provider 原生 | 兼容的 provider 可借协议触发或专用端点返回原生 checkpoint。兼容性绑定模型和 provider，换模型时可从原始历史或较早兼容边界重建 |

**提示词**以追加的 user 消息给到摘要模型。固定章节为：

```text
Objective
Requirements
Decisions
Work State
  Completed / Active / Blocked
Next Move
Relevant Files
Important Context
```

要求使用简短条目，保留精确路径、符号、命令、报错、URL 和 ID，保留未解决的用户请求以及提交、推送或合并状态。相关文件最多 15 项，当前规则和环境由下一窗口重新提供。再次压缩时，以新证据修正旧摘要，移除已解决或过时的事项。模型被要求只写摘要，避免调用工具。实现检测至少一个预期标题，未命中时追加格式提醒再试一次。

源码：[V2 配置与行为](/Users/laonger/Documents/Work/self/coding_agent/opencode/services/site/src/docs/content/compaction.mdx) · [阈值](/Users/laonger/Documents/Work/self/coding_agent/opencode/packages/core/src/session/compaction.ts:1222) · [后台预计算](/Users/laonger/Documents/Work/self/coding_agent/opencode/packages/core/src/session/compaction.ts:354) · [提示词与更新规则](/Users/laonger/Documents/Work/self/coding_agent/opencode/packages/core/src/session/compaction.ts:178) · [恢复近期文本](/Users/laonger/Documents/Work/self/coding_agent/opencode/packages/core/src/session/history.ts:270)

### 优缺点与可借鉴机制

- **优点**。固定摘要章节方便接手任务和检查输出，更新提示词明确处理旧状态。摘要加消息引用节省重复存储。后台预计算有机会把摘要请求移出主流程。
- **代价**。格式校验只检查标题，关键信息仍可能遗漏。附件和工具结果转成文本会失去部分证据。后台摘要可能从未被采用，但生成成本已发生。
- **可借鉴**。保留精确标识与未解决请求，更新摘要时让较新证据覆盖旧状态。先实现可重放的文本检查点，再用同样的历史边界接入后台预计算。

## 4. 综合设计方案

按本地优先、支持多 provider、允许关闭后恢复会话设计。第一版采用 **OpenCode 的结构化摘要、Codex 的持久化检查点和 Claude Code 的环境重载**。建议阈值是设计初值，可按模型和实际任务调整。

### 会话状态与检查点

| 数据 | 保存内容 |
|---|---|
| 会话日志 | 按序保存原始消息、工具调用、结果和引用 |
| 压缩检查点 | 摘要正文、`covered_through_seq`、`keep_from_seq` 和生成时的历史版本 |
| 当前工作环境 | 项目规则、工作目录和任务状态，组装请求时从对应来源重新加载 |

`covered_through_seq` 是摘要覆盖的末尾，`keep_from_seq` 是保留原文的起点。第一版在完整消息组之间切分，保留工具调用与结果的配对。重新打开会话时，从有效检查点和后续日志恢复工作进度，从当前环境读取项目规则。

### 在模型请求前检查并压缩

1. **检查触发条件**。先用有效输入窗口的 **85%** 做可配置的自动触发线，并确保剩余空间满足本轮输出预留。手动 `/compact` 可带重点。普通模型请求超限时，压缩后重试一次。固定规则或工具定义占满窗口时报告具体占用。
2. **选边界**。近期原文预算可从 **8K tokens** 起步，随可用窗口调整。按完整消息组切分，保留工具调用及对应结果，当前待处理的用户消息保持原文。
3. **写摘要**。输入由上一份摘要和本次新增的被覆盖历史组成。输出采用固定标题。原始资料若仍可读取，记下路径和用途。
4. **校验并提交**。检查历史版本与覆盖范围。持久化检查点后再切换活动窗口。生成失败或保存失败时沿用当前窗口。压缩期间追加、且未被覆盖的消息从日志接上。历史回退或编辑导致覆盖范围失效时，放弃该结果。
5. **恢复上下文**。从磁盘重新加载当前规则，取最新有效检查点，再按序加入保留原文和新消息。冷启动恢复走同一条路径。检查点告诉模型做到哪一步，磁盘和运行时告诉模型项目现在的状态。

### 第一版提示词

```text
为继续同一任务的 agent 生成交接摘要。只输出摘要。

## 目标
## 用户约束与未处理请求
## 已完成的工作与关键决定
## 验证结果
## 待办与阻塞
## 相关文件与证据

每节简短，没有内容时写“无”。
保留必要的精确路径、符号、命令和关键错误。
对影响任务范围的用户要求，尽量保留原话。
区分已执行的验证、验证结果、尚未执行的检查和推测。
已有摘要时，用新事实修正旧状态，移除已解决的待办。
项目规则会单独加载。对能重新读取的文件，记下路径和用途。
```

### 实现顺序与验收

| 顺序 | 实现 | 验收 |
|---|---|---|
| 1 | 手动压缩、结构化摘要、近期原文保留 | 压缩后能说清目标、改动、最新验证结果和下一步 |
| 2 | 自动触发、检查点、冷启动恢复 | 压缩失败仍可用旧窗口。压缩后重启能接上。并发追加的消息只出现一次 |
| 3 | 规则重载与模型切换 | 压缩后读到当前规则。切换模型后仍可重建会话 |
| 4 | 按需加入后台预计算和 provider 原生压缩 | 校验历史变更后的回退，实测等待时间、闲置摘要成本和任务接续质量 |

贯穿验收用例采用同一个登录超时任务。先提出兼容旧接口的约束，修改后跑一次失败的测试，修复后再跑成功，最后留一个未完成的回归检查。连续压缩两次并重启，检查 agent 是否保留约束、识别最新测试结果，并继续正确的下一步。
