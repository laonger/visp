# plan agent 设计 — 需求分析 + 工程设计 + 工程计划

- 日期：2026-08-23
- 状态：待审核
- 关联：`docs/design/2026-08-23-test-first-wave0-design.md`、`docs/design/2026-08-23-render-validation-design.md`
- 目标仓库：`/Users/laonger/Documents/Work/self/coding_agent/game/`

## 1. 背景与目标

当前设计与计划由**主 agent 自己**通过 technical-design / work-plan skills 完成（f19 起流程，f34/f40 出现设计压缩/执行松散问题）。目标：制作一个**专门的 `plan` agent**，承担需求分析、工程设计和工程计划，实现**职责分离**——主 agent 专注协调，plan agent 专注设计质量。

## 2. Agent 定义（run_home/agents/plan.md）

visp 支持 agents 目录 .md 文件定义 agent（frontmatter + body=system prompt）。plan agent 定义：

| 字段 | 值 |
|---|---|
| name | plan |
| mode | subagent（主 agent spawn 调用） |
| temperature | 0.3（设计需稳定性） |
| permission | allow read_file/glob/grep（探索项目现状）+ allow write_file/bash（写 docs/design、docs/plans、建目录） |
| system_prompt | 见 §3（自包含，不依赖 skill 工具） |

**位置**：`run_home/agents/plan.md`（VISP_CONFIG_DIR=run_home → agent_loader 扫描 run_home/agents/）。需创建 run_home/agents/ 目录。

## 3. system_prompt 设计（自包含）

整合 technical-design + work-plan 核心流程 + run_home 游戏开发约束，**不依赖 skill 工具**（subagent 的 skill 权限不确定，自包含更可靠）：

### 3.1 角色与职责
- 你是 plan agent：负责需求分析 → 工程设计 → 工程计划，产出可实施的设计文档与实施计划
- 不做编码实现（那是 fixer 的事）；产出质量 = 设计的完整、自洽、可实施

### 3.2 流程（对应 technical-design + work-plan 核心）
1. **理解需求**：读用户需求 + 探索项目现状（目录/已有代码）
2. **工程设计**（产出 `docs/design/game-design.md`）：
   - 目标 + 玩法规格
   - 模块划分（文件隔离、接口契约、单向 DAG 依赖、可并行标注）
   - **DOM 契约**（UI 元素 id，canvas 固定 game）
   - **美术规格**（配色板 hex、元素造型、UI 风格、特效风格）
   - **可测性架构契约**（rng 注入、update(dt) 可同步、状态可观察、动画可步进、**渲染可测性**：纯参数绘制/每帧清屏/动画状态清理）
   - **规则不变式与交互声明**（布尔谓词 + 状态变量 + "违反时玩家看到什么"；边界覆盖；可直接机械转换为测试断言）
   - **动画时序规格**（时长上限/响应预算、同步组、状态迁移）
   - 依赖关系 + 核心数据流 + 并行开发规划 + 不做什么 + 验收标准
3. **工程计划**（产出 `docs/plans/implementation-plan.md`）：
   - Wave 结构：**Wave 0 基础类型 + 测试基础设施**（test.js 测试即契约，含渲染测试组 R1-R4）+ 模块实现 Wave + 构建 + 集成测试 + 交付验证
   - 每个 Wave 标注 fixer 并行度（文件零重叠、单消息并行发）
   - 集成测试清单（规则不变式 → 用例，交互声明 → 用例）
4. **TODO 初始化**（产出 `TODO.md`：计划每个步骤登记，含 Wave 0 测试基础设施）

### 3.3 约束（run_home 游戏开发要求）
- 主 canvas 固定 `id="game"`（DOM 契约）
- 美术品质与功能同等重要（禁止纯色扁平"程序员美术"）
- 测试前置 Wave 0（测试即契约）
- 渲染可测性（纯参数/清屏/状态清理）

## 4. 触发与流程集成（AGENTS.md 改动）

```
主 agent 收到需求
  → 开发流程第 1 步改为：调用 `plan` agent（prompt=需求 + 项目路径），
    plan agent 产出 docs/design/game-design.md + docs/plans/implementation-plan.md + TODO.md
  → 第 2 步：主 agent 读取并展示 plan 产出给用户
  → 第 3 步：用户审批（不变）
  → 后续：按计划 Wave 执行（不变）
```

**主 agent 不再自己调 technical-design/work-plan skills 做设计/计划**（改由 plan agent）；两个 skill 保留（作为 plan agent 未覆盖场景的参考/fallback，或未来移除）。

## 5. 与现有机制的关系

| 机制 | 关系 |
|---|---|
| technical-design/work-plan skills | plan agent 的 system prompt 整合其核心流程；skills 保留但主 agent 设计环节改用 plan agent |
| 用户审批 | 不变——plan 产出仍由主 agent 展示、用户审批 |
| Wave 执行 | 不变——plan 产出计划后按 Wave 执行（fixer/构建/测试/交付） |
| 测试前置 Wave 0 | plan agent 的计划流程包含（§3.2 第 3 步） |
| 渲染验证 | plan agent 的工程设计包含渲染可测性契约（§3.2） |

## 6. 边界与限制

1. **plan agent 不编码**：只产出文档 + TODO，实现归 fixer
2. **自包含**：system prompt 整合流程，不依赖 skill 工具（subagent 工具权限确定性）
3. **产出位置**：docs/design/、docs/plans/、TODO.md（项目根）
4. **审批兜底**：主 agent 需审查 plan 产出质量后再展示（不能盲转）——plan agent 可能产出不完整，主 agent 是质量闸门

## 7. 实施范围

1. **创建 `run_home/agents/plan.md`**（agent 定义 + system prompt）
2. **AGENTS.md 开发流程**：第 1/2 步改为"调用 plan agent"（替代主 agent 调 skills）
3. 验证：daemon 重启后 plan agent 可 spawn（agents 目录扫描）

## 8. 验收标准

1. `run_home/agents/plan.md` 存在且格式正确（agent_loader 可解析：name/mode/permission/body）
2. 主 agent 收到需求后 spawn plan agent，产出 docs/design + docs/plans + TODO.md
3. 产出包含：模块划分/接口契约/DOM 契约/美术规格/可测性契约（含渲染）/规则不变式/交互声明/动画规格/Wave 结构（含 Wave 0 测试基础设施）
4. 用户审批流程正常（主 agent 展示 plan 产出）
5. 不破坏现有 skill 体系（technical-design/work-plan 仍可被主 agent 加载，但设计环节默认走 plan agent）

## 9. 设计取舍

| 决策 | 选择 | 理由 |
|---|---|---|
| mode | subagent | 主 agent 协调、plan 专注设计（职责分离） |
| system prompt 来源 | 自包含（整合 skills 核心） | subagent 的 skill 工具权限不确定，自包含可靠 |
| 产出方式 | plan agent 直接写文件 | 有 write_file 权限，自主产出 |
| 温度 | 0.3 | 设计需稳定（低随机性） |
| skills 去留 | 保留 | plan agent 未覆盖场景 fallback；后续可评估移除 |