# System Prompt 快照持久化设计

## 1. 目标

把每次实际发送给 LLM 的 system 部分（system prompt 文本 + tools 参数）拼接为完整快照，按 `[provider]/[model]/[cwd]` 为 key 持久化到 SQLite，记录内容哈希（SHA-256）与 token 数（二期填入）。在 daemon 启动与模型切换时执行 upsert：key 不存在则新建，hash 不同则更新，相同则不动。

用途：追踪 system 侧真实 payload 的变化（rules 变更、工具增减、prompt 模板修改等），为 token 效率分析提供数据。

## 2. 模块划分

| 模块 | 职责 |
|---|---|
| `visp-core` | 新增纯拼接能力（无 IO）：产出最终 system content + tool definitions 序列化文本 |
| `visp-db` | 新增 `prompt_snapshot` 表（migration v6→v7）+ 对应 repo 的 upsert API |
| `visp-daemon` | 编排：启动时与 ConfigUpdate 成功后调用拼接、计算哈希、upsert |
| `visp-config` | 不改动（provider/model 信息已在 `LlmConfig` 中） |

约束对齐：`visp-core` 保持零 IO（拼接是纯函数）；所有 DB 操作在 daemon 侧完成。

## 3. 详细设计

### 3.1 拼接方法（visp-core）

**原则：不重新实现组装逻辑，复用真实发送路径**。`agent_loop.rs:243-289` 中 `PromptBuilder::build` 产出 messages 后取 `tool_registry.definitions()`，快照必须来自同一条路径，保证"快照 = 真实发送内容"。

- 输入：`system_prompt_template`、`RuleSet`（`rule_engine.get_active_rules()`）、`ToolRegistry`、`AgentKind`、`working_dir`、日期字符串
- 输出：`SystemPromptSnapshot { system_content: String, tools_json: String }`
- 快照文本 = `system_content` + 分隔标记 + `Vec<ToolDefinition>` 的 JSON 序列化（`serde_json`）
- 工具顺序稳定性：`definitions()` 顺序由注册顺序决定，daemon 启动时注册顺序固定（内置工具 → MCP → sub-agent 工具），天然稳定，无需额外排序
- `use_tool = false` 时 tools 部分为空串
- **固定占位日期**：`date_str` 是 `PromptBuilder::build` 的入参（`prompt.rs:57`），快照路径传入固定值 `2000-01-01`，使 hash 只反映结构性内容（模板 + rules + 工具集），日期变化不触发更新。快照与真实发送内容允许日期行差异
- 实现方式：将 `agent_loop.rs` 中"构建 system 部分"的逻辑提取为可独立调用的函数，agent loop 与快照构建共用

### 3.2 存储层（visp-db）

新表 `prompt_snapshot`：

| 列 | 类型 | 说明 |
|---|---|---|
| id | INTEGER PK | 自增 |
| provider | TEXT | 如 `openai` / `anthropic` |
| model | TEXT | 模型名 |
| cwd | TEXT | 项目工作目录（key 的一部分） |
| prompt_text | TEXT | 完整快照文本（system content + tools JSON），不截断 |
| hash | TEXT | prompt_text 的 SHA-256（hex 编码） |
| tokens | INTEGER NULL | 二期填入 |
| created_at | TEXT | 首次创建时间 |
| updated_at | TEXT | 最近更新时间 |

- `UNIQUE(provider, model, cwd)` 作为业务 key：同一模型在不同项目下各自保留快照，互不覆盖
- migration：`Migrator::VERSION` 6→7，沿用现有幂等模式（`CREATE TABLE IF NOT EXISTS` + `pragma_table_info` 补列检查）
- 时间格式与 `session`/`message` 表现有时间列保持一致
- repo API（新增 `prompt_snapshot_repo.rs`，对齐 `session_repo.rs` 模式）：
  - `get_by_key(provider, model, cwd)` → 查已有记录
  - `upsert(...)`：不存在 → insert（created_at = updated_at = now）；存在且 hash 不同 → update prompt_text/hash/updated_at（created_at 保留）；存在且 hash 相同 → 不做任何写入

### 3.3 daemon 编排

**哈希算法**：SHA-256（`sha2` crate，RustCrypto，纯 Rust），hex 编码存储。非安全场景，仅用于变更检测。

**触发点 1 —— daemon 启动**：在 `main.rs` 中 ToolRegistry（步骤 4）、RuleEngine（步骤 6）、session store（步骤 7）均就绪后执行：用默认主 agent 配置构建一次快照 → 哈希 → upsert。

**追加段公共方法（visp-agent）**：真实发送的 system prompt 在 `start_loop` 后追加了 `.visp/agents/*.md` 的 agent prompt 与 sub-agent 委派指南（`orchestrator.rs:573-597`）。这两部分内容均只依赖启动时构建的 `AgentRegistry`，不依赖 session 状态，可在 session 创建前生成。将其提取为公共方法（输入 registry + 主 agent 定义，输出完整追加段），orchestrator 写 session 与 daemon 构建快照共用同一实现，避免逻辑漂移。唯一 session 依赖点是 `has_images` 分支（带图片的会话跳过委派指南，`orchestrator.rs:586`）；快照采用无图片变体（含委派指南，绝大多数会话的真实形态），带图片会话的差异作为已知偏差记录。


**触发点 2 —— 模型切换**：`service.rs:692` `ConfigUpdate` 应用成功（`session_mgr.update_config` 返回 Ok）后，用更新后的 `LlmConfig` 构建 + upsert。同步执行（快照文本几十 KB 级别，SQLite 写入毫秒级，不构成延迟问题）。

**key 的取值**：`[provider]/[model]/[cwd]`，来自 `LlmConfig`（`LlmModelConfig.provider` + `model` 字段）与 daemon 的工作目录。

### 3.4 token 数（二期）

- 列预留 NULL，本期不填
- 二期方案（备忘，不在本期实现）：优先用 provider 返回的真实 usage（input tokens，`UsageInfo` 已有），在该 provider/model 下一次真实调用后回填；无真实调用时退化为 `message.rs` 现有估算

## 4. 核心数据流

```
启动：
  config 加载 → ToolRegistry 注册 → RuleEngine → store 打开
    → build_snapshot(默认主 agent, cwd, 当前日期) → 哈希
    → visp-db upsert(provider/model 为 key)

模型切换：
  TUI /model → ConfigUpdate(gRPC) → session 配置更新成功
    → build_snapshot(新 LlmConfig 对应形态) → 哈希
    → upsert：无记录新建 / hash 变化更新 / 相同跳过
```

## 5. 已识别的待决策问题

见讨论（不写入定稿前文档）。

## 5.1 实现附注（2026-11-30 实施后补充）

- **store 访问**：`SessionManager` 独占主连接且不暴露内部 store，启动期与 ConfigUpdate 期均另开短生命周期 `SqliteSessionStore` 连接写入（`main.rs` 步骤 8.7.6 / `service.rs` `SnapshotCapture`）；memory 驱动跳过捕获
- **key 的 provider**：`LlmConfig.provider` 为 `Option<String>`，未配置时落为 `"default"`
- **base 模板来源**：与 `SessionManager::create` 同源（`load_system_prompt_template(working_dir)`），appendix 经 `build_agent_prompt_appendix` 取 `default` agent 生成
- **prompt_text 组成**：`system_content + tools_json` 直接串联（tools_json 为空时仅 system_content）；哈希为 SHA-256 hex
- **sub-agent spawn 路径**：不注入委派指南（子 agent 可见工具受 `allowed_sub_agents` 过滤，全量指南有误导性），保持原行为
- **tokens**：捕获写入 DB（Inserted/Updated）时向该 key 的 LLM 发探测请求 `[system(prompt_text), user("1+1=?")]`，取 `usage.input_tokens` 写入 tokens 列（含问题本身约几个 token 开销）；LLM 失败/超时 30s → tokens 保持 NULL，快照照常写入；Unchanged 不发请求

## 5.2 增补（2026-12-12）：拼接方法抽离 + 变化 diff 观测

- **拼接方法独立成函数**：`visp-daemon` 的 `prompt_snapshot::assemble_prompt_text(system_content, tools_json)`
  是"一次请求实际发送的 system 部分"的唯一拼接入口（`tools_json` 为空时仅 `system_content`），
  hash 与入库文本都由它产出，避免两处拼接口径漂移。
- **`snapshot_text` 列不引入**（migration v9 已撤销，`Migrator::VERSION` 保持 8）：原设计意图是给
  "实际发给 LLM 的文本"与"面向展示的文本"预留分叉位（展示层脱敏/截断时二者才会不同），因此首版做成
  与 `prompt_text` 双写同一份文本、hash 仍只算 `prompt_text`。复核后确认当前没有分叉需求，双写状态下
  该列不承载任何独立功能，撤销无功能损失；表结构仍为单列 `prompt_text` 承载全部拼接内容。若某库已残留
  该列，缺省值 `''` 不影响既有读写（`migration_tolerates_leftover_snapshot_text_column` 覆盖）。
- **hash 变化时输出 diff**：`capture_and_upsert` 发现同 key 的 hash 变化且旧 `prompt_text` 非空时，
  以 `tracing::warn!` 输出"裁掉公共前后缀行"的局部 diff（`-`/`+` 行，上限 120 行 / 8000 字符，
  超出标注 `(diff truncated)`），便于直接定位是模板、rules 还是工具定义变化导致快照更新。

## 6. 不做什么

- 不改变真实发送路径的任何行为（快照是旁路观测）
- 不实现 token 计数（二期）
- 不为 sub-agent 建立独立快照（主 agent 快照已覆盖 system 侧 token 大头；sub-agent 工具集依赖运行时过滤、按需 spawn，扩展 key 维度留待有真实需求时再做）
- 不做 TUI/UI 展示
- 不截断 `prompt_text`，完整保存（快照是观测数据，截断会破坏 hash 的变更检测语义；几十 KB 单行对 SQLite 无压力）
- 不做历史版本表（每 key 只保留最新一份，旧内容被覆盖即丢弃）

## 7. 验收标准

1. 启动 daemon 后，SQLite 中出现 `prompt_snapshot` 记录，`prompt_text` 与该 provider/model 下一次真实 LLM 调用实际发送的 system 部分一致（除日期行使用占位值 `2000-01-01` 外；可用 `.visp/last-prompt.json` 对照验证）
2. 再次启动（内容无变化）不产生任何 DB 写入
3. 修改 rules / 增删工具 / 切换模型后重启或切换，对应 key 的 `prompt_text`、`hash`、`updated_at` 更新，`created_at` 不变
4. `cargo build / clippy -D warnings / fmt --check / test --workspace` 全过
