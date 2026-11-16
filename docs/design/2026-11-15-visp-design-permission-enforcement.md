# visp 权限系统接入执行路径设计

## 1. 目标

让 Agent 权限规则（`PermissionRule`）从"合并后传递但无人消费"的死数据，变成真正约束工具执行的闸门。

一句话：**在工具执行前检查权限规则，在子 agent 生成前校验委派资格，让规则真实生效。**

## 2. 现状与缺口

### 2.1 数据流现状（规则只走了一半）

```
AgentDefinition.permission
        │
        ▼
merge_permissions（orchestrator.rs:494 / 730-738）✅ 已实现
        │
        ▼
Session.permission（持久化到 SQLite）✅ 已实现
        │
        ▼
AgentLoopContext.permission_rules（agent.rs:419）✅ 已实现
        │
        ▼
ToolContext.permission_rules（agent_loop.rs:1449 → tool.rs:31）✅ 已实现
        │
        ▼
check_permission ❌ 零生产调用方 —— 链路到此断裂
```

### 2.2 缺口清单

| # | 缺口 | 位置 | 性质 |
|---|------|------|------|
| G1 | 工具执行前无权限检查 | agent_loop.rs:1455 前 | 安全缺口（核心） |
| G2 | spawn 子 agent 不校验 allowed_sub_agents / 父规则 | orchestrator.rs:655-1009 | 纵深防御缺口 |
| G3 | 内置 fixer 的 deny 规则名 `"task"` 已过时 | builtin_agents.rs:134 | 规则语义缺口 |
| G4 | 文件 agent 的 allowed_sub_agents 不解析、恒空 | agent_loader.rs:246 | 功能缺口 |
| G5 | approved_tools 按工具名记录，bash Always Allow 放行后续一切命令 | agent_loop.rs:1313 | 审批粒度缺口 |
| G6 | bash_confirm_mode 配置无人读取 | main.rs:390 | 死配置 |
| G7 | gRPC 直连 read_file 不带规则 | service.rs:993 | 低风险，明确不做 |
| G8 | merge_permissions 兜底 deny 传播：子 agent 合并结果第 0 位是父 session 的兜底 `*: Deny / *`，通配轮先命中 → 子 agent 一切工具被拒 | orchestrator.rs:734-738 + agent_definition.rs:64-70 | **潜伏致命**（终审发现） |

### 2.3 已有防线（保持不动）

- 深度限制：`compute_depth >= max_depth(5)` 拒绝（orchestrator.rs:670-680）
- 工具可见性过滤：子 agent 的 `allowed_sub_agents` 为空时拿不到任何 agent 工具（orchestrator.rs:47-70, 923-925）——当前实际掐断孙 agent 递归的机制
- bash 命令黑名单 `is_blocked`（bash.rs:84-99）
- MCP 工具恒需审批（visp-mcp/src/tool.rs:156-159）

## 3. 模块划分

| 模块 | 职责 | 类型 |
|------|------|------|
| visp-core / agent_loop | 新增权限闸门：工具执行前调用 check_permission | 修改 |
| visp-agent / orchestrator | spawn 前校验 allowed_sub_agents + 父规则 | 修改 |
| visp-core / agent_definition | check_permission 签名扩展（is_agent_tool）+ 伪键匹配 | 修改 |
| visp-agent / builtin_agents | default 补 `*: Allow`；fixer 改纯枚举规则 | 修改 |
| visp-daemon / agent_loader | 解析 frontmatter 的 allowed_sub_agents；零规则 agent 警告 | 修改 |
| visp-config | McpServerConfig 新增 allowed_agents 字段 | 修改 |
| visp-mcp + visp-core/tool | Tool trait 增加 mcp_server()；spawn 过滤 MCP 工具 | 修改 |
| visp-core / agent_loop | bash_confirm_mode 接线：false 时跳过 bash 审批 | 修改 |
| visp-core / agent_definition | merge_permissions 跳过父级通配兜底 deny（G8 前置必修） | 修改 |
| docs/examples | 子 agent 样例文件（严格白名单示范） | 新增 |

## 4. 各模块详细设计

### 4.0 权限语义定案：严格显式白名单

**核心规则：未匹配 = 拒绝。** 想要权限必须显式声明 Allow，主 agent 也不例外。

- **兜底**：`merge_permissions` 现有逻辑（无显式 `*: deny` 则追加 `*: Deny / *`）本身就是严格语义，**一行不改**。
- **Allow 是主机制，Deny 仅作减法**，只出现在两个场景：
  1. `*: Allow` + 例外（如 `agent: Deny`）——主要服务于 MCP 等动态工具名无法枚举的场景；
  2. 父级收权：`merge_permissions` 将父 session/父 agent 的 deny 规则传递给子 agent（继承机制）。
- **内置 agent 允许两种写法**（终审修订）：
  - `default`（主 agent）：补 `*: Allow / *`（否则出厂即全拒）；
  - `fixer`：**保留减法写法** `[*: Allow / *, agent: Deny / *]`（去掉过时的 `task: Deny`）。终审发现：fixer 若改纯枚举将失去 MCP 工具——MCP 工具名动态（带 server 前缀）无法静态枚举，而 fixer 当前经 `*: Allow` 意外可用 MCP；严格语义下纯枚举会把这份能力掐断。减法写法语义清晰："允许一切工具但禁止委派"；
  - `explorer` / `vision`：保持显式枚举，不动。其枚举不含 MCP 工具 → 严格语义下**失去 MCP 访问**（当前因 `check_permission` 默认 Allow 而意外可用）——符合其专职定位，文档写明；
  - `painter`：保持空规则——已核实其系统提示词明确"不使用任何工具"且 `steps: Some(1)`、生图走 `image_generation_model` 模型侧，严格语义下空 = 不能调工具，恰好符合设计。
- **与 4.5 `allowed_agents` 的叠加语义**：`allowed_agents` 只管**可见性**（spawn 时过滤）；能否使用取决于 agent 自身规则。fixer（`*: Allow`）可用 MCP；explorer/vision（纯枚举）不可用。两层独立，文档写明。
- **匹配算法**：`pattern` 为对序列化参数 JSON 的**子串包含匹配**（`args_str.contains(&rule.pattern)`），非 glob。维持算法不改，文档按此描述；注意子串匹配可能过宽（如 pattern `"src"` 会匹配任何参数含 src 的调用）。
- **文件 agent 兼容**：零规则的文件 agent 在严格语义下全拒。loader 加载时对零规则 agent 打一条警告日志；文档与示例文件明确"严格白名单"写法。

### 4.1 agent_loop 权限闸门（对应 G1）

**位置**：`execute_tool_calls` 内、每个 tool call 的执行路径上，插在审批判定之前、取消检查之后。

**流程**：

```
取消检查 → 【新增】权限检查 → 审批判定 → PreToolUse → registry.execute
```

**行为规则**：

1. `ctx.permission_rules` 为 `None` 或空列表 → **全部拒绝**（严格语义；default 主 agent 已内置 `*: Allow`，行为不变）。
2. 有规则时，对每个 tool call 调用 `check_permission(工具名, 参数JSON, 规则集, is_agent_tool)`。
3. `Denied(reason)` → **不执行、不弹审批**，直接构造 `is_error=true` 的 ToolResult 返回给模型，内容包含拒绝原因，文案固定为 `Permission denied by agent rules: <reason>`。模型能看到拒绝原因并自行调整策略，循环不中断。
4. `Allowed` → 进入原有审批判定流程。
5. 权限拒绝同样发出一条事件（复用现有 ToolResult 事件通道），保证 TUI/ACP 能看到"被拒绝"的工具卡片。
6. **呈现定案（Q1）**：复用现有错误样式，不做专门样式/错误类别标记——文案 `Permission denied by agent rules:` 前缀已足够让用户分辨"规则拒绝"vs"工具失败"，避免 ToolResult 结构 → 事件协议 → TUI/ACP 渲染的跨层改动（ACP 侧适配成本翻倍，且权限拒绝是低频事件）。

**设计决策**：

- 检查点选在 agent_loop 而非 ToolRegistry.execute：registry 还被 gRPC 直连等旁路使用，在 loop 层检查可以精确携带 session 上下文，且不影响旁路语义。
- deny 优先于审批：规则是静态声明（agent 定义者意图），审批是运行时交互；声明性 deny 不应被运行时审批覆盖。

### 4.2 agent 工具的规则匹配（对应 G3）

**签名扩展**：

```rust
pub fn check_permission(
    name: &str,
    args: &serde_json::Value,
    rules: &[PermissionRule],
    is_agent_tool: bool,   // 新增
) -> PermissionDecision
```

**匹配轮次**（轮次优先于列表顺序，无顺序陷阱）：

1. 精确名：`permission == 工具名`；
2. 伪键（仅 `is_agent_tool == true` 时）：`permission == "agent"`；
3. 通配：`permission == "*"`。

每轮按列表顺序取第一条命中；全部轮次无命中 → **拒绝**（严格语义）。

**M1 修正**：现有实现末尾为"无匹配默认 Allow"（agent_definition.rs:141-142），与严格白名单矛盾。子 agent 规则集经 merge 后有 `*: Deny / *` 兜底、到不了该分支，但主 agent 规则直接来自 AgentDefinition.permission、不经 merge——漏配 `*: Allow` 时未声明工具会默认放行。修法：末尾改为 `Denied("permission denied: no rule allows tool '<name>'")`；合并后规则集行为不变，注释（97-98 行）同步更新，依赖默认 Allow 的既有单测随行为调整。

**效果示例**：

- fixer 纯枚举（内置写法）：不含任何 agent 工具 → 无法委派。
- 用户配置 `[*: Allow, agent: Deny]`：允许一切工具但禁止委派（MCP 场景必需的减法写法）。
- 用户配置 `[explorer: Allow, agent: Deny]`：精确轮先命中 → 允许 explorer、禁止其他委派。

**调用点**：agent_loop 闸门处查 registry 得 `ToolType::Agent`；orchestrator spawn 校验处恒传 `true`。现有调用方仅测试，签名变更无生产波及。

### 4.3 orchestrator spawn 校验（对应 G2）

**位置**：`spawn_sub_agent` 内、查到 agent 定义之后、`create_sub` 之前。

**校验项**（任一失败 → 向请求方返回错误 ToolResult，不创建 session）：

1. **allowed_sub_agents 校验**：若父 agent 定义的 `allowed_sub_agents` 非空且不含 `subagent_type` → 拒绝。空列表语义维持现状：不限制（工具可见性过滤已兜底）。
2. **父规则校验**：用父 session 已合并的 `permission` 规则对"委派工具"做一次 check_permission（`is_agent_tool=true`，工具名 = subagent_type，参数取 SpawnRequest 的 prompt）。deny → 拒绝。

**设计决策**：这是纵深防御。第一道防线是工具可见性过滤（LLM 看不到就不会调用），本校验防的是 registry 漂移、过滤逻辑回归、以及主 agent 注册时不按自身 `allowed_sub_agents` 过滤工具表的既有缺口（main.rs:47-57 无条件注册全部 AgentTool）——orchestrator 侧按**父 agent** 名单校验恰好补上此洞。

### 4.4 文件 agent 的 allowed_sub_agents 解析（对应 G4）

frontmatter 新增可选字段 `allowed_sub_agents`（字符串列表），loader 解析；缺省为空（不限制，与内建语义一致）。

**联动**：解析后，文件定义的子 agent 将真正获得委派能力，此时 4.3 的校验和 4.1 的闸门（agent 工具也会被 check_permission 检查）共同保证安全；`max_depth=5` 兜底递归。

### 4.5 MCP 工具的子 agent 可见性：`allowed_agents`（新增需求）

**背景**：skill 无 agent 范围配置（仅 name/description 注入 prompt，已核实）；MCP 侧同样空白。本节为全新配置项。

**配置**（`McpServerConfig` 新增，`#[serde(default)]`）：

```toml
[[mcp.servers]]
name = "playwright"
# ... 现有字段 ...
allowed_agents = ["explorer", "fixer"]   # 可省略
```

- 空/缺省 = 不限制（所有子 agent 可用），与 `allowed_sub_agents` 约定一致。
- **主 agent 强制可用**，不受此配置约束（主 agent 注册不走过滤，天然满足）。
- 校验从宽：名单中出现不存在的 agent 名仅打警告日志，不报错。

**执行点**：扩展 `filter_tools_for_sub_agent`（orchestrator.rs:49）——`ToolType::Mcp` 的工具，取其所属 server 的 `allowed_agents`，非空且不含**当前被 spawn 的 agent 名** → 不纳入该子 agent 的工具表。嵌套 spawn 同理逐层判断。

**暴露 server 名**：`Tool` trait 增加默认方法 `fn mcp_server(&self) -> Option<&str> { None }`，`McpToolAdapter` 覆写返回 `Some(&self.server_name)`（tool.rs:32 已有该字段）。避免 downcast，其他工具实现零改动。

**配置传递**：daemon 启动时从 `McpConfig` 提取 `server_name → allowed_agents` 映射，传入 Orchestrator。

**与权限闸门的关系**：两道独立的门。`allowed_agents` 决定工具**看不看得见**（spawn 时过滤）；agent 自己的 permission 规则决定**用不用得了**（调用时闸门）。例如 explorer 的白名单未列 MCP 工具，即使 `allowed_agents` 包含 explorer 也调不了——两层语义独立叠加。

### 4.6 子 agent 样例文件（新增需求）

`docs/examples/` 下新增一个文件 agent 样例（如 `docs/examples/sub-agent-example.md`），内容按严格白名单语义编写：frontmatter 含 name/description/allowed_sub_agents/permission（显式 Allow 枚举 + 兜底说明），正文为系统提示词。作为 4.4 的配套文档示范。

**加载路径**（终审核实）：loader 只扫描 `agent_dirs`（`~/.config/visp/agents/` → `.visp/agents/`，后者覆盖前者同名，agent_loader.rs:30-31, 78-87），`docs/examples/` 不会被自动加载。样例文件头部注明"复制到 `.visp/agents/` 方可生效"。

### 4.7 bash_confirm_mode 接线（对应 G6，已定案）

**现状**：config → `AgentConfig` 已打通（config.rs:626 → main.rs:390 → agent.rs:442），但 agent_loop 从不读——接线到一半。bash 审批实际由 `requires_approval_for`（bash.rs:235-243：破坏性命令或需审批命令 → 弹审批）决定。

**定案：接线**。agent_loop 审批判定处读取 `bash_confirm_mode`：`false` 时跳过 bash 工具的审批（其余工具不受影响）；权限闸门与黑名单 `is_blocked`（bash.rs:84-99）照常生效。语义：配置级"bash 永不弹审批"，服务于 headless/自动化场景——该语义 permission 规则表达不了（规则 Allow 后仍走审批判定），故保留配置而非删除。

**传递路径**（终审核实）：`AgentLoopContext` 无 `AgentConfig`（agent.rs:403-424，仅含 LlmConfig），需新增 `bash_confirm_mode: bool` 字段，由 orchestrator 构造 ctx 时从 `AgentConfig` 填入（与 `permission_rules` 同路径）。判定"是 bash"按工具名 `== "bash"`（与 approved_tools 的记录方式一致）。

### 4.8 approved_tools 粒度（对应 G5，已定案：本次不做）

**现状**：bash 仅对高危命令弹审批，但用户对某条命令点 Always Allow 后，`approved_tools` 记录工具名 `"bash"`，本 session 后续所有 bash 命令（含高危）自动放行——粒度从"该命令"膨胀到"该工具"。

**定案：维持现状，文档写明**"Always Allow = 本 session 该工具全放行"，`is_blocked` 黑名单为底线。按命令前缀记录（如 `cargo build` → 放行 `cargo *`）涉及 approved_tools 结构与审批 UI 文案，另立后续需求，不纳入本次。

### 4.9 merge_permissions 兜底 deny 传播修复（对应 G8，终审发现）

**问题**：`spawn_sub_agent` 的合并调用（orchestrator.rs:734-738）第 1 组参数传 `parent_session.permission`——这是父 session 的**已合并规则**，末尾含合并产物兜底 `*: Deny / *`。`merge_permissions` 第 1 步"复制父 session 的全部 deny 规则"会把该兜底复制到子 agent 规则列表**第 0 位**；`check_permission` 通配轮按列表顺序取第一条命中 → 子 agent 一切工具被拒。

**为何至今潜伏**：`check_permission` 零生产调用方（G1），合并结果从未被真正检查。闸门接线后此 bug 立即生效——**所有子 agent 全瘫**，是本次改动的前置必修项。

**修法**：`merge_permissions` 第 1、2 步复制父级 deny 时**跳过通配全匹配 deny**（`permission == "*" && pattern == "*"`）：
- 父级"全拒"的意图由子 agent 自身合并结果的兜底（第 4 步）天然保证，无需复制；
- 具体 deny（如 `bash: Deny / "rm -rf"`）照常传递，跨代 deny 链保持；
- 父 agent 定义中显式声明的 `*: Deny / *` 同样跳过——父全拒时父自身无法委派，不会产生子 agent，跳过无损；
- 主 agent 调用点（orchestrator.rs:494）父级传 `&[]`，不受影响。

**回归测试**：父 session 规则含兜底 deny 时，spawn 子 agent 后子 agent 按自身规则正常 Allow/Deny；父级具体 deny 仍传递；父级显式通配 deny 不阻断子 agent 自身 Allow。

## 5. 核心数据流（修补后）

```
LLM tool call
   │
   ▼
agent_loop: 取消检查
   │
   ▼
agent_loop: check_permission(工具名, args, 规则集, is_agent_tool)   ← 新增闸门
   │  Denied → is_error ToolResult（含原因），跳过执行
   ▼ Allowed
agent_loop: requires_approval_for + approved_tools 审批
   │
   ▼
registry.execute
   │
   ├─ 普通工具 → 直接执行
   └─ AgentTool → SpawnRequest → orchestrator.spawn_sub_agent
              │
              ├─ 深度检查（已有）
              ├─ allowed_sub_agents 校验        ← 新增
              ├─ 父规则 check_permission 校验    ← 新增
              ├─ 工具表过滤（agent 工具 + MCP allowed_agents）← 扩展
              └─ merge_permissions → 子 agent loop（其工具执行同样过 4.1 闸门）
```

## 6. 反思记录（已消解的阻塞问题）

- **B1（已消解）**：`merge_permissions` 兜底 `*: Deny` 与闸门接线后会使空规则主 agent 全拒。定案：采纳严格显式白名单语义，兜底不改，default 补 `*: Allow`，painter 保持空规则（符合其"不用工具"设计）。用户否决了"声明即白名单"（方案 C）与"删兜底默认放行"（方案 B）两个折中，理由：权限必须显式声明才可预期。

- **B7（已消解）**：子 agent 为何要继承父级权限？澄清：继承是 **deny-only**（Allow 从不传递，子 agent 能力完全由自身规则决定），目的是防权限逃逸——父被 deny 的能力若不随委派传递，父 LLM 可把指令塞进委派 prompt 让 `*: Allow` 的 fixer 代跑，deny 形同虚设（confused deputy）。定案：**保留 deny 继承**，G8 修复（4.9）随之成为前置必修项。

- **B2（已消解）**：伪键 `agent` 需工具类型信息。定案：`check_permission` 增加 `is_agent_tool: bool`，轮次 精确名 → 伪键 → `*`；否决调用点两次独立检查的方案（会破坏 `explorer: Allow` + `agent: Deny` 的优先级语义）。
- **I1（已消解）**：`pattern` 实为子串包含匹配而非 glob，文档按实际语义描述（见 4.0）。
- **M1（已消解）**：`check_permission` 末尾"无匹配默认 Allow"是严格语义最后一处缺口（主 agent 规则不经 merge、漏配即漏网）。定案：末尾改为拒绝，见 4.2 M1 修正。
- **I2（已消解）**：主 agent 注册不按自身 allowed_sub_agents 过滤工具表，由 4.3 的父名单校验补洞。
- **M3（记录不动）**：`start_loop` 硬编码 `agent_kind=Primary / depth=0`（session.rs:383-386），与本设计无关。
- **B4（终审发现，已消解）**：merge_permissions 兜底 deny 传播——spawn 合并时父 session 已合并规则中的兜底 `*: Deny / *` 被当作父 deny 复制到子 agent 规则第 0 位，通配轮先命中 → 子 agent 全瘫。现状潜伏（check_permission 无生产调用方），闸门接线后立即生效。定案：merge 复制父级 deny 时跳过通配全匹配 deny，见 4.9（G8，前置必修）。
- **B5（终审发现，已消解）**：内置 agent 纯枚举 × MCP 动态工具名矛盾——MCP 工具名带 server 前缀无法静态枚举，fixer 改纯枚举会掐断其 MCP 能力。定案：A 方案——两层独立（allowed_agents 管可见性、permission 规则管可用性），fixer 保留减法写法（`*: Allow` + `agent: Deny`，同一套 check_permission 机制、现有通配语法，非单独机制），explorer/vision 保持枚举并接受失去 MCP（专职定位），见 4.0。
- **B6（终审核实，无虞）**：painter 空规则——已核实其"不使用任何工具"（builtin_agents.rs:203）且生图走模型侧（`image_generation_model`），全拒无碍；resume 走 `start_main_agent` 同路径，MCP 过滤天然覆盖，无需额外边界处理。用户已确认。

## 7. 不做什么

- 不改动 `check_permission` 的匹配算法本身（子串匹配语义维持现状），仅增加 `is_agent_tool` 入参与伪键轮次。
- 不做规则热更新/运行时修改规则（reload 机制已覆盖定义级更新）。
- 不给 gRPC 直连 read_file 路径接权限（用户主动操作，非模型发起）。
- 不做基于路径的文件权限细粒度控制（pattern 已可匹配参数，够用）。
- 不改动 MCP 工具的审批策略（恒需审批已足够保守）。
- 不给 skill 增加 agent 范围配置（本次仅 MCP；skill 如需同款能力另立需求）。

## 8. 待讨论问题

- ~~Q1 deny 的用户可见性~~：已定案，复用现有错误样式 + 自解释文案（见 4.1 第 6 条）。
- ~~Q2 `agent` 伪权限键~~：已定案，采纳（见 4.2）。
- ~~Q3 文件 agent 的 allowed_sub_agents 解析~~：已定案，纳入本次（见 4.4）。
- ~~Q4 approved_tools 粒度~~：已定案，本次不做、文档写明（见 4.8）；按命令前缀记录另立后续需求。
- ~~Q5 bash_confirm_mode~~：已定案，接线（见 4.7）。

## 9. 验收标准

1. 给某 agent 配置 `bash: Deny / *` 后，该 agent 的会话中模型调用 bash 返回权限拒绝错误，命令不执行，循环继续。
2. fixer 被委派后调用任何 agent 工具被拒（减法写法 `agent: Deny / *`）；其非 agent 工具（含 MCP，若 `allowed_agents` 可见）正常可用。
3. orchestrator 收到不在父 agent `allowed_sub_agents`（非空时）名单内的 SpawnRequest，返回错误且不创建子 session。
4. 文件 agent frontmatter 声明 `allowed_sub_agents: [explorer]` 后，该 agent 能且只能委派 explorer。
5. **无规则（空列表 / None）= 全部拒绝**（严格白名单）；default 主 agent 因内置 `*: Allow / *` 行为与现状一致。
6. 现有单 agent 模式回归测试全部通过。
7. MCP server 配置 `allowed_agents = ["explorer"]` 后：explorer 可见该 server 工具，fixer 不可见；主 agent 不受配置影响恒可见；缺省（空）时所有子 agent 可见。
8. `docs/examples/` 下存在子 agent 样例文件，采用严格白名单写法；复制到 `.visp/agents/` 后可被 loader 正常加载（`docs/examples/` 本身不在扫描目录内）。
9. `bash_confirm_mode = false` 时 bash 调用不再弹审批直接执行；`true`（默认）时高危命令照常弹审批；两种模式下权限 deny 与 `is_blocked` 黑名单均照常拦截。
10. **G8 回归**：父 session 合并规则含兜底 `*: Deny / *` 时，spawn 的子 agent 按自身规则正常 Allow/Deny（不被父兜底阻断）；父级具体 deny（如 `bash: Deny / "rm -rf"`）仍传递到子 agent。
