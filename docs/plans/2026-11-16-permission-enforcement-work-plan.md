# visp 工作计划：权限系统接入执行路径

> 输入设计：`docs/design/2026-11-15-visp-design-permission-enforcement.md`（已定稿，含 B4-B7 终审定案）

## 概述

将 `PermissionRule` 从"合并后传递但无人消费"接线为真实闸门：工具执行前权限检查（G1）、spawn 委派校验（G2）、内置规则修正（G3）、文件 agent allowed_sub_agents 解析（G4）、MCP allowed_agents 可见性配置（新增）、bash_confirm_mode 接线（G6）、merge 兜底 deny 传播修复（G8，前置必修）。严格显式白名单语义：**未匹配 = 拒绝**。

不做：G7（gRPC 直连 read_file）、approved_tools 粒度（G5，另立需求）、规则热更新、skill agent 范围配置。

## 步骤 1：agent_definition 基础修正（G8 + G3/M1，同文件串行）

### 1a：merge_permissions 跳过父级通配兜底 deny（G8，前置必修）

#### 🔴 红 — 测试（visp-core / agent_definition）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 父规则含兜底 `*: Deny / *`，子规则 `[bash: Allow / *]` → merge 结果中父兜底未被复制到第 0 位 | 兜底不传播 |
| 2 | 父级具体 deny（如 `bash: Deny / "rm"`）仍被复制进子规则 | 跨代 deny 链保持 |
| 3 | 子规则无显式 `*: deny` 时，兜底 `*: Deny / *` 仍追加在末尾 | 现有兜底行为回归 |
| 4 | 父定义显式声明的 `*: Deny / *` 同样被跳过不复制 | 父全拒时不会产生子 agent，跳过无损 |

#### 🟢 绿 — 实现
merge_permissions 第 1、2 步复制父级 deny 时，过滤掉 `permission == "*" && pattern == "*"` 的父级 deny（父级"全拒"由子 agent 自身合并结果的兜底天然保证）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core agent_definition && cargo check -p visp-core`

#### ♻️ 重构
无。

#### 📦 提交
`fix(agent_definition): merge_permissions 跳过父级通配兜底 deny，防止子 agent 全拒 (G8)`

### 1b：check_permission 签名扩展 + 伪键轮 + M1 末尾拒绝

#### 🔴 红 — 测试（visp-core / agent_definition）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | `is_agent_tool=true`，规则 `[explorer: Allow, agent: Deny]`：调 explorer → Allowed；调 fixer → Denied | 伪键轮优先级 |
| 2 | `is_agent_tool=true`，规则 `[*: Allow, agent: Deny]`：任意 agent 工具 → Denied | 伪键轮先于通配轮 |
| 3 | `is_agent_tool=false`：`agent: Deny` 规则不影响普通工具匹配 | 伪键仅对 agent 工具生效 |
| 4 | 规则 `[bash: Allow / *]` 调 read_file → Denied("no rule allows tool 'read_file'") | M1：末尾拒绝 |
| 5 | 空规则列表 → 任意调用 Denied | 严格语义 |
| 6 | 既有依赖"默认 Allow"的单测随新行为调整并通过 | 回归修正 |

#### 🟢 绿 — 实现
`check_permission` 增加第 4 参 `is_agent_tool: bool`；匹配轮次：精确名 → 伪键（仅 is_agent_tool）→ 通配，每轮按列表顺序取第一条命中；全部轮次无命中 → `Denied("permission denied: no rule allows tool '<name>'")`。注释（97-98 行）同步更新。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core agent_definition && cargo check --workspace`

#### ♻️ 重构
无。

#### 📦 提交
`feat(agent_definition): check_permission 增加伪键轮与严格白名单末尾拒绝 (G3/M1)`

## 步骤 2：独立基础改动（三文件并行）

### 2a：builtin_agents 内置规则修正

#### 🔴 红 — 测试（visp-agent / builtin_agents）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | default 规则含 `*: Allow / *` | 主 agent 出厂可用 |
| 2 | fixer 规则为 `[*: Allow / *, agent: Deny / *]`，不含 `"task"` | 减法写法（B5 定案） |
| 3 | painter 规则为空列表 | 空规则有意为之（B6） |
| 4 | explorer / vision 保持显式枚举不变 | 专职定位，失去 MCP 可接受 |

#### 🟢 绿 — 实现
按 4.0 定案改 `builtin_agents.rs`：default 补通配 Allow；fixer 去 `task: Deny` 改减法写法。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-agent builtin_agents`

#### 📦 提交
`feat(builtin_agents): default 补 *: Allow，fixer 改减法写法 (G3/B5)`

### 2b：agent_loader 解析 allowed_sub_agents + 零规则警告

#### 🔴 红 — 测试（visp-daemon / agent_loader）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | frontmatter 含 `allowed_sub_agents = ["explorer"]` → 解析进定义 | G4 主路径 |
| 2 | 缺省该字段 → 空列表（不限制语义） | 兼容缺省 |
| 3 | 字段类型非字符串列表 → 解析报错 | 错误路径 |
| 4 | 零规则 agent 加载时输出警告日志 | 严格语义提示 |

#### 🟢 绿 — 实现
frontmatter 新增可选 `allowed_sub_agents`（字符串列表）；loader 对 `permission` 为空/缺省的 agent 打警告日志。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-daemon agent_loader`

#### 📦 提交
`feat(agent_loader): 解析 allowed_sub_agents 并对零规则 agent 警告 (G4)`

### 2c：Tool trait 增加 mcp_server()

#### 🔴 红 — 测试（visp-mcp + visp-core/tool）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 默认实现返回 `None` | 其他工具零改动 |
| 2 | `McpToolAdapter` 覆写返回 `Some(server_name)` | 暴露归属 |

#### 🟢 绿 — 实现
`Tool` trait 增加默认方法 `fn mcp_server(&self) -> Option<&str> { None }`；`McpToolAdapter` 覆写返回 `Some(&self.server_name)`。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-mcp && cargo check --workspace`

#### 📦 提交
`feat(tool): Tool trait 增加 mcp_server() 暴露 MCP 归属`

## 步骤 3：闸门与校验接线（两文件链并行）

### 3a：agent_loop 权限闸门（G1）

#### 🔴 红 — 测试（visp-core / agent_loop）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | `permission_rules` 为 None 或空 → 任意工具调用返回 `is_error=true` ToolResult，文案 `Permission denied by agent rules: ...`，工具未执行 | 严格语义 |
| 2 | 规则 deny → 不执行、不弹审批，直接返回拒绝 ToolResult，循环继续 | deny 优先于审批 |
| 3 | 规则 allow → 进入原有审批判定流程 | 正常路径 |
| 4 | agent 工具调用时 `is_agent_tool=true` 传入 check_permission | 伪键轮生效 |
| 5 | 拒绝时发出 ToolResult 事件（TUI/ACP 可见） | Q1 呈现定案 |

#### 🟢 绿 — 实现
`execute_tool_calls` 内、取消检查之后、审批判定之前插入权限检查；`Denied(reason)` 构造 `is_error=true` ToolResult（含固定前缀文案）返回模型。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core agent_loop && cargo check --workspace`

#### 📦 提交
`feat(agent_loop): 工具执行前权限闸门，严格白名单语义 (G1)`

### 3b：orchestrator spawn 校验（G2）

#### 🔴 红 — 测试（visp-agent / orchestrator）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | 父 `allowed_sub_agents` 非空且不含 `subagent_type` → 返回错误 ToolResult，不创建子 session | 名单校验 |
| 2 | 名单含该 agent → 校验通过 | 正常路径 |
| 3 | 名单为空 → 不限制（维持现状语义） | 兼容 |
| 4 | 父规则对委派 deny（伪键轮）→ 拒绝；allow → 通过 | 父规则校验 |

#### 🟢 绿 — 实现
`spawn_sub_agent` 内、查到定义之后、`create_sub` 之前：①名单校验；②用父 session 已合并规则对"委派工具"做 check_permission（`is_agent_tool=true`，工具名 = subagent_type，参数取 SpawnRequest prompt）。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-agent orchestrator && cargo check --workspace`

#### 📦 提交
`feat(orchestrator): spawn 前校验 allowed_sub_agents 与父规则 (G2)`

## 步骤 4：扩展接线（与步骤 3 同文件，链内串行）

### 4a：MCP allowed_agents 可见性过滤（orchestrator，接 3b 之后）

#### 🔴 红 — 测试（visp-agent / orchestrator）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | server `allowed_agents` 非空且不含当前 agent → 该 server 工具不进子 agent 工具表 | 过滤主路径 |
| 2 | 名单含当前 agent → 工具可见 | 正常路径 |
| 3 | 名单空/缺省 → 所有子 agent 可见 | 兼容缺省 |
| 4 | 主 agent 不受配置影响，恒可见 | 主 agent 豁免 |
| 5 | 嵌套 spawn 逐层判断 | 递归场景 |
| 6 | 名单含不存在 agent 名 → 仅警告不报错 | 从宽校验 |

#### 🟢 绿 — 实现
`McpServerConfig` 新增 `#[serde(default)] allowed_agents: Vec<String>`（步骤 1 Wave 1 的 config 改动在此消费）；daemon 启动提取 `server_name → allowed_agents` 映射传入 Orchestrator；`filter_tools_for_sub_agent` 对 `ToolType::Mcp` 按 `tool.mcp_server()` 查映射过滤。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-agent orchestrator && cargo test -p visp-config && cargo check --workspace`

#### 📦 提交
`feat(orchestrator): MCP 工具按 allowed_agents 过滤子 agent 可见性`

> 注：`McpServerConfig.allowed_agents` 字段本身在 Wave 1 任务 B（1c）先行落地，本步骤消费。

### 4b：bash_confirm_mode 接线（agent_loop，接 3a 之后）

#### 🔴 红 — 测试（visp-core / agent_loop）
| # | 测试用例 | 简明描述 |
|---|---------|---------|
| 1 | `bash_confirm_mode=false`：高危 bash 命令不弹审批直接执行 | G6 主路径 |
| 2 | `true`（默认）：高危命令照常弹审批 | 默认行为回归 |
| 3 | 两种模式下权限 deny 均照常拦截 | 闸门优先 |
| 4 | 两种模式下 `is_blocked` 黑名单均照常拦截 | 黑名单独立 |
| 5 | 非 bash 工具不受 false 影响 | 作用域限定 |

#### 🟢 绿 — 实现
`AgentLoopContext` 新增 `bash_confirm_mode: bool`，orchestrator 构造 ctx 时从 `AgentConfig` 填入；审批判定处对工具名 `== "bash"` 且 mode=false 时跳过审批。

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-core agent_loop && cargo check --workspace`

#### 📦 提交
`feat(agent_loop): bash_confirm_mode=false 时跳过 bash 审批 (G6)`

## 步骤 5：收尾（Wave 4）

### 5a：子 agent 样例文件
`docs/examples/sub-agent-example.md`：frontmatter 含 name/description/allowed_sub_agents/permission（显式 Allow 枚举 + 兜底说明），正文系统提示词；头部注明"复制到 `.visp/agents/` 方可生效"。

#### 📦 提交
`docs: 新增文件 agent 样例（严格白名单示范）`

### 5b：全量回归
`cargo test --workspace && cargo clippy --workspace`；对照设计稿第 9 节验收标准 1-10 逐条核对。

#### 📦 提交
`test: 权限系统接入全量回归`

## Wave 并行策略

### Wave 1：基础层（2 个并行任务）
- 任务 A（agent_definition.rs，串行）：1a → 1b
- 任务 B（visp-config）：`McpServerConfig.allowed_agents` 字段 + serde 测试（1c，已并入 4a 的红测试前置）

### Wave 2：独立基础改动（3 个并行任务）
- 任务 A：2a（builtin_agents.rs）
- 任务 B：2b（agent_loader.rs）
- 任务 C：2c（tool trait / McpToolAdapter）

### Wave 3：闸门与校验（2 个并行任务，文件内串行）
- 任务 A（agent_loop.rs）：3a → 4b
- 任务 B（orchestrator.rs）：3b → 4a

### Wave 4：收尾（串行）
- 5a → 5b

## 依赖关系总览

```
1a → 1b ──────────────┬→ 3a → 4b ─┐
                      │           ├→ 5a → 5b
1c(config字段) ───────┼→ 3b → 4a ─┘
2a ───────────────────┤
2b ───────────────────┤
2c ───────────────────┘
```

## 测试覆盖汇总

| Wave | 并行数 | 模块/包 | 步骤 | 测试用例 |
|------|--------|---------|------|---------|
| 1 | 2 | visp-core/agent_definition, visp-config | 1a, 1b, 1c | 4 + 6 + serde |
| 2 | 3 | visp-agent, visp-daemon, visp-mcp | 2a, 2b, 2c | 4 + 4 + 2 |
| 3 | 2 | visp-core/agent_loop, visp-agent/orchestrator | 3a, 3b, 4a, 4b | 5 + 4 + 6 + 5 |
| 4 | 1 | docs + workspace | 5a, 5b | 验收标准 1-10 |

## 备注

- G8（1a）是前置必修：不修则 3a 接线后所有子 agent 全瘫。
- check_permission 签名变更（1b）现有调用方仅测试，无生产波及。
- explorer/vision 严格语义下失去 MCP 为有意行为（B5 定案），文档已写明。
- 1b 的 M1 修正会使依赖"默认 Allow"的既有单测失败，随步骤调整（测试用例 #6）。
- 每个子步骤 = 一个 commit，红→绿→重构→提交。

---

## 执行记录（2026-11-16 完成）

全部步骤已执行完毕，每步一个 commit（红→绿→提交）：

| 步骤 | Commit | 说明 |
|------|--------|------|
| 1a (G8) | a140e00d | merge_permissions 跳过父级通配兜底 deny |
| 1b (G3/M1) | f275b2f4 | check_permission 伪键轮 + 严格白名单末尾拒绝 |
| 1c | 74dbe9ca | McpServerConfig.allowed_agents 字段 |
| 2a (B5) | 38be5d7e | builtin_agents：default 补 `*: Allow`，fixer 改减法 |
| 2b (G4) | be7324d8 | agent_loader 解析 allowed_sub_agents + 零规则警告 |
| 2c | d2807e8f | Tool trait 增加 mcp_server() |
| 3a (G1) | 4f76d047 | agent_loop 工具执行前权限闸门 |
| 3b (G2) | 2e4836a5 | orchestrator spawn 前校验 allowed_sub_agents 与父规则 |
| 4b (G6) | b81b9bbc | bash_confirm_mode=false 跳过 bash 审批 |
| 4a | 0690f924 | MCP 工具按 allowed_agents 过滤子 agent 可见性 |
| 5a | （未提交，见下） | docs/examples/sub-agent-example.md 样例文件 |
| 5b | 577e7f47 + 5741003f | 回归修复：agent_tests/observability_e2e 补 allow-all 规则；config 示例文件测试路径跟随 docs/examples 重命名 |

### 与计划的偏差

1. **Wave 3/4 编排调整**：4b（bash_confirm_mode）与 4a（MCP 过滤）均需改 orchestrator.rs，为避免写冲突改为串行（先 4b 后 4a），其余按计划并行。
2. **4b 实现偏离**：`start_loop` 保留原签名（约 65 处调用点），新增 `start_loop_with_bash_confirm_mode` 完整入口；生产调用方（orchestrator 主/子 agent）已改用新方法并从 `agent_config` 传入，其余调用点默认 true。
3. **agent_loader 实际位于 visp-agent**（计划文档误写为 visp-daemon），不影响结果。
4. **3a 派发一次网络错误后重试成功**。
5. **计划外修复**：visp-config 5 个示例文件测试因 docs/ → docs/examples/ 重命名失败（既有问题），随 5b 顺手修复（5741003f）。

### 验收结果

- 全量 `cargo test --workspace`：除 `visp-daemon filewatch_integration::missing_dir_is_remounted_and_rescanned` 外全部通过。该测试为既有 flaky（文件监听时序敏感，并行负载下偶发；单跑稳定通过），与本次改动无关。
- `cargo check --workspace --all-targets` 通过。
- 验收标准逐条核对：严格白名单（None/空全拒）、default 主 agent 不受影响、审批流不变、bash_confirm_mode=false 仅跳过审批且 deny/黑名单仍拦截、子 agent 继承父规则、嵌套委派逐层校验、MCP allowed_agents 可见性过滤（主 agent 豁免、逐层生效）、allowed_sub_agents spawn 校验、文件 agent frontmatter 解析与零规则警告、样例文件齐备——均满足。
