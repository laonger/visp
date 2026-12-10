# Visp Coding Agent 上下文剪裁设计

[原始分享回复](https://chatgpt.com/s/t_6b16d93de3c08191a284300b79d7bf7e)

Visp 可以利用工具语义、资源版本和任务状态识别过期或重复的上下文。确定性规则负责判断哪些内容已经失效或可以从其他条目找回。上下文接近预算时，再集中剪裁发给模型的内容，原始记录仍可用于诊断或恢复。

## 1. 消息与元数据

在原始消息外维护结构化元数据。内部索引留在 Agent 侧，只有构建模型请求时选出的消息与替代内容进入推理上下文。以下 Rust 代码用于说明架构，实际接入需结合 Visp 源码验证。

```rust
struct ContextEntry {
    id: String,
    message: Message,
    kind: ContextKind,
    token_count: usize,
    created_at: u64,
    last_accessed_at: u64,
    resources: Vec<ResourceRef>,
    status: ContextStatus,
    pinned: bool,
}

enum ContextKind {
    SystemPrompt,
    UserMessage,
    AssistantMessage,
    FileRead,
    FileWrite,
    SearchResult,
    DirectoryListing,
    CommandOutput,
    TestResult,
    TaskState,
    Summary,
}

enum ContextStatus {
    Active,
    Stale,
    Superseded,
    Archived,
}

struct ResourceRef {
    path: String,
    version: Option<String>,
    line_range: Option<(usize, usize)>,
}
```

`Stale` 表示引用的资源版本已经变化，`Superseded` 表示已有条目完整替代内容，`Archived` 表示原文可从归档恢复。剪裁前应检查 `pinned`、近期工具调用保护以及其他消息保护规则。

## 2. 各类上下文的剪裁规则

### 2.1 文件变更后标记旧版本

维护「归一化路径 → 当前内容 hash」和「路径 → 引用该文件的消息 ID」两个索引。每次读取记录完整文件版本，部分读取额外记录行范围。文件修改成功并确定新版本后，把仍引用旧版本的条目标记为 `Stale`。

例如先读取 `main.rs` V1（3,200 tokens），编辑后再读取 V2（3,400 tokens）。构建下一次模型请求时可以剪裁 V1，保留 V2。需要分析修改前后的行为时，可恢复 V1 并明确标注为历史快照。

路径归一化应让 `./src/main.rs` 与 `src/main.rs` 指向同一资源。文件变更检测还需覆盖 Bash 命令、`git checkout`、`cargo fmt` 和外部编辑。内容 hash 用于确认版本，修改时间可作为触发重新检查的信号。

### 2.2 同版本文件读取按范围覆盖

当路径与版本相同，且新条目的起始行不晚于旧条目、结束行不早于旧条目时，旧条目可标记为 `Superseded`。例如同一文件依次读取第 1–100、1–200、1–300 行，第三次读取覆盖前两次。第 1–100 行与第 80–200 行仅部分重叠，前一次仍提供第 1–79 行。第一版只处理单条读取的完整覆盖。

### 2.3 工具结果按指纹去重

搜索结果的指纹记录工具名、参数 hash、结果 hash 和工作区 revision。工具名、参数和输出均相同时，才可按原方案的指纹规则标记重复。工作区 revision 另外用于判断结果的时效性。同一条命令在文件变化后可能返回不同输出。

| 工具 | 去重依据 |
| --- | --- |
| `grep` / `rg` | 参数 + 结果 hash |
| `list_files` | 路径 + 结果 hash |
| `read_file` | 路径 + 版本 + 行范围 |
| `git diff` | 参数 + diff hash |
| `git status` | 参数 + 输出 hash |
| `glob` | 搜索条件 + 结果 hash |

指纹去重只处理「完全相同的重复」。查询类结果（grep/glob/list_files/git diff/git status）本质是某个 revision 下工作区状态的快照，还需要独立的过期机制，见 2.3.5。

### 2.3.5 查询类结果按工作区 revision 过期

每条查询类 ContextEntry 创建时记录当时的 workspace_revision。`WorkspaceChanged` 事件把 revision 落后的查询条目标记为 `Stale`（该机制同时覆盖文件读取条目）。Stale 只表示进入剪裁候选池，实际剪裁仍须通过 `keep_recent_tool_calls`、近期访问与引用保护规则。

各工具的真实失效粒度不同：

| 工具 | 真实失效条件 | 粒度 |
| --- | --- | --- |
| `git diff` / `git status` | 仓库任何变更 | 仓库级（revision 级天然正确） |
| `grep` / `rg` | 命中文件内容变化或文件集变化 | 文件交集级 |
| `glob` | 命中文件内容变化或文件集变化 | 文件集级 |
| `list_files` | 该目录条目集合变化（增/删/改名）；纯内容修改不影响 listing 有效性 | 目录级 |

第一版统一使用 revision 级（过度标记但信息可通过 `restore_context` 恢复），路径级精细失效留待后续。

`git status` / `git diff` 额外享受「自我替代」规则：同参数新调用且 revision 更新时，旧结果标记为 `Superseded` 而非 `Stale`（新结果完整覆盖语义，剪裁无信息损失）。grep/glob 参数不同的新调用不能替代旧结果，只能标 `Stale`。

revision 递增来源：`write_file`/`edit_file` 成功、任何 bash 命令执行后（激进策略，配合保护规则兜底）、外部编辑与 `git checkout` 等通过文件 watcher 或 mtime/hash 抽查检测。漏标只是少剪（安全），错标可恢复，因此宁可激进。

建议优先级：stale 查询结果约 80，低于 stale 文件内容（90）与 Superseded（95），高于已完成阶段（50）。

### 2.4 在工具层结构化测试输出

工具返回时直接解析命令、退出码、通过数、失败数、跳过数、运行时长、工作区 revision 和原始输出引用。例如：

```json
{
  "command": "cargo test",
  "exit_code": 0,
  "passed": 128,
  "failed": 0,
  "skipped": 0,
  "duration_ms": 2340,
  "workspace_revision": 12,
  "raw_output_id": "output_028"
}
```

原分享用 8,000 tokens 的原始日志和 100 tokens 的结构化输出说明可能的节省，两个数字均为示意。失败时额外保留用例名、断言的预期值和实际值、相关堆栈、编译错误和警告，以及原始输出引用。

### 2.5 按工作区版本识别历史测试结果

检测到工作区修改时递增 revision，每次执行测试都记录对应版本。

| 执行步骤 | 测试结果 | Revision | 在 Revision 3 的状态 |
| --- | --- | --- | --- |
| 1 | FAILED | 1 | 历史结果 |
| 3 | FAILED | 2 | 历史结果 |
| 5 | PASSED | 3 | 当前结果 |

同一组测试在最新版本通过后，旧失败日志可成为剪裁候选。`cargo test test_prune` 通过只验证该命令覆盖的范围，不能据此认定先前 `cargo test` 的所有失败均已解决。历史日志中仍有价值的诊断结论应先写入 Task State 或 Memory。

### 2.6 按任务生命周期处理已完成阶段

| 阶段 | 工作 | 示例状态及上下文占用 |
| --- | --- | --- |
| Explore | 读取目录、搜索代码、分析结构 | 已完成，18,000 tokens |
| Design | 分析问题、确定方案 | 已完成，6,000 tokens |
| Implement | 修改代码、解决编译问题 | 进行中，12,000 tokens |
| Verify | 运行测试、检查回归 | 未开始 |

探索结束后，已确认可回收的目录列表、搜索输出和旧代码可批量移出活动上下文。任务状态应保留入口、上下文管理器和消息存储的位置，原始历史不可变等设计决策，以及供应商消息校验等未解决问题。只有任务阶段划分可靠且结论已经保存时，才启用自动阶段剪裁。

## 3. 剪裁时保留工具调用配对

在构建模型请求时替换工具结果的正文。保留 `role`、`tool_call_id` 及供应商要求的交互结构，使结果能继续与原调用配对。以下是以 `call_001` 为例的替换结果：

```json
{
  "role": "tool",
  "tool_call_id": "call_001",
  "content": "[Pruned: outdated file content. Path: main.rs. Re-read if needed.]"
}
```

| 剪裁原因 | 占位符示例 |
| --- | --- |
| 文件版本过期 | `[Pruned: stale file content]` |
| 文件读取被覆盖 | `[Pruned: superseded by call_008]` |
| 搜索结果重复 | `[Pruned: duplicate search result]` |
| 历史日志归档 | `[Pruned: archived output_028]` |
| 任务阶段完成 | `[Pruned: completed task phase]` |
| 上下文预算限制 | `[Pruned: context budget limit]` |

原始消息历史保持不可变。可提供 `restore_context(entry_id)` 取回历史内容。恢复的旧文件应带有路径、版本与历史快照标识。需要当前文件内容时重新读取。

## 4. 事件驱动架构

工具执行器生成事件，上下文索引增量维护有效性，剪裁引擎在达到调度条件时生成计划。文件变更可以立即标记 (条目失效)，等到需要回收预算时再更改活动上下文。

```rust
enum ContextEvent {
    ToolCompleted { call_id: String, tool_name: String },
    FileChanged {
        path: PathBuf,
        old_version: String,
        new_version: String,
    },
    WorkspaceChanged { revision: u64 },
    TaskCompleted { task_id: String },
    PhaseCompleted { phase_id: String },
}
```

## 5. 可插拔策略

策略读取同一份上下文快照并返回候选。引擎集中去重、检查保护规则、估算 token 收益并生成剪裁计划。

```rust
trait PruningStrategy: Send + Sync {
    fn name(&self) -> &'static str;
    fn evaluate(&self, context: &ContextSnapshot) -> Vec<PruningCandidate>;
}

struct PruningCandidate {
    entry_id: String,
    reason: PruningReason,
    estimated_saved_tokens: usize,
    priority: u32,
}

enum PruningReason {
    StaleResource,
    Superseded,
    Duplicate,
    ObsoleteTestResult,
    CompletedPhase,
    BudgetExceeded,
}
```

```text
context/
├── manager.rs
├── history.rs
├── index.rs
├── builder.rs
├── pruning/
│   ├── mod.rs
│   ├── engine.rs
│   ├── stale_resource.rs
│   ├── superseded.rs
│   ├── duplicate.rs
│   ├── test_result.rs
│   ├── completed_phase.rs
│   └── token_budget.rs
└── compression/
    ├── mod.rs
    └── engine.rs
```

## 6. 候选优先级

下表为原分享提出的初始设计值。先处理可确定的信息冗余，再考虑需要推断信息价值的候选。

| 优先级 | 剪裁策略 | 信息丢失风险 | 需要 LLM |
| ---: | --- | --- | --- |
| 100 | 完全重复的工具结果 | 极低 | 否 |
| 95 | 被完整覆盖的文件读取 | 极低 | 否 |
| 90 | 已失效的文件内容 | 低 | 否 |
| 85 | 已结构化保存的成功日志 | 低 | 否 |
| 80 | 已失效的查询类结果（grep/glob/list_files/git diff/git status，见 2.3.5） | 中低 | 否 |
| 70 | 被同范围新测试替代的历史日志 | 中低 | 否 |
| 50 | 已完成阶段的工具结果 | 中 | 不一定 |
| 30 | 长时间未使用的工具结果 | 中高 | 否 |
| 10 | 基于语义相关性的剪裁 | 较高 | 视实现而定 |

## 7. 延迟剪裁与 Token 预算

频繁修改提示词前缀可能降低 Prompt Cache 命中率。日常只更新索引和状态，达到占用阈值并有足够可回收 token 时集中执行剪裁。具体阈值按模型供应商的缓存计费和实际任务负载调整。

```yaml
pruning:
  enabled: true
  trigger_ratio: 0.60
  target_ratio: 0.40
  min_reclaim_tokens: 4096
  keep_recent_tool_calls: 8
  strategies:
    duplicate: true
    superseded: true
    stale_resource: true
    obsolete_test_result: true
    completed_phase: false
    semantic_relevance: false
```

原分享的模拟取有效预算 100,000 tokens。当前占用 68,000，预计回收 24,000，高于 4,096 的最小回收量，因此可执行剪裁。剪裁后仍占 44,000，距 40,000 的目标差 4,000，可再考虑压缩。

原分享也提到 Anthropic Context Editing 的工具结果清理和 `clear_at_least` 参数，作为占位内容及最小回收量的参考。供应商的请求格式与缓存行为需在实际接入时验证。

## 8. 确定性判断的边界

| 判断问题 | 确定性规则能否解决 |
| --- | --- |
| 文件是否修改、两次输出是否相同、读取范围是否覆盖 | 能，通过版本、指纹和区间判断 |
| 测试是否通过、测试结果是否对应当前版本 | 能，通过结构化测试结果和 revision 判断 |
| 旧文件或错误信息将来是否还有价值 | 无法完全判断，保留归档和必要的诊断结论 |
| 某个方案为何放弃、历史分析是否仍与后续任务相关 | 难以单靠规则判断，可由任务状态、摘要或 Memory 承载 |

## 9. Visp 第一版范围

| 模块 | 实现难度 | 预期收益 |
| --- | --- | --- |
| Tool Result Clearing（工具结果正文替换） | 低 | 高 |
| Duplicate Detection（工具结果去重） | 低 | 中 |
| Resource Version Tracking（资源版本跟踪） | 中 | 高 |
| File Read Coverage（文件读取范围覆盖） | 低 | 中高 |
| Structured Tool Output（工具结果结构化） | 中 | 高 |

语义相关性剪裁、自动阶段剪裁、基于 LLM 的逐条重要性评分留待后续评估。

```rust
loop {
    let snapshot = context.snapshot();
    let plan = pruning_engine.evaluate(&snapshot);

    if pruning_engine.should_apply(&plan) {
        context.apply_pruning(plan);
    }

    if context.needs_compression() {
        context.compress().await?;
    }

    let messages = context.build_messages();
    let response = llm.chat(messages).await?;
    let events = executor.execute(response).await?;
    context.handle_events(events);
}
```

接入时需验证各供应商的消息格式、签名推理块、并行工具调用，以及外部文件修改检测。

## 与缓存管理的对应关系

| 缓存系统 | Agent 上下文系统 |
| --- | --- |
| Cache Entry | Context Entry |
| Cache Invalidation | 上下文失效 |
| Cache Eviction | 上下文剪裁 |
| Cache Deduplication | 上下文去重 |
| Cache Capacity | Token Budget |
| Persistent Storage | Message Archive |
| Cache Reload | Context Restore |
| Data Compression | Context Compression |
