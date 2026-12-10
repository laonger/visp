对于 Coding Agent，上下文剪裁真正困难的地方，不是如何删除一条 Message，而是：

**如何在不调用 LLM 的情况下，判断某条历史消息已经失去价值，并且删除它之后不会影响 Agent 的后续决策。**

如果是给 Visp 实现这套机制，我建议采用**基于工具语义、资源版本和任务生命周期的确定性剪裁机制**，而不是简单地按照消息时间、消息数量或者 token 数量进行删除。

## **一、首先改造 Message 的数据结构**

很多 Agent 的上下文管理实际上只有这样一个结构：

```
struct Message {
    role: Role,
    content: String,
}
```

这种结构很难实现精细化剪裁，因为 Context Manager 不知道 `content` 里面究竟是什么。

建议在原始 Message 之外，为工具调用结果建立结构化元数据。

```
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
```

其中：

```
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
```

```
enum ContextStatus {
    Active,
    Stale,
    Superseded,
    Archived,
}
```

资源引用可以定义为：

```
struct ResourceRef {
    path: String,
    version: Option<String>,
    line_range: Option<(usize, usize)>,
}
```

这样 Context Manager 就不需要分析自然语言，而是可以直接通过元数据判断某条上下文是否过期、重复或者已经被替代。

注意，这些元数据是 Agent 内部使用的，**不需要发送给 LLM，也不会因此增加推理 token。**

## **二、具体怎么剪裁不同类型的上下文？**

### **1. 已经失效的源代码：基于版本失效机制**

这是最容易实现、判断依据也最明确的一种剪裁。

假设 Agent 执行了以下操作：

Step 1

**read_file("main.rs")**

读取 main.rs，版本 V1

3,200 tokens

Step 2

**edit_file("main.rs")**

修改 main.rs，版本变为 V2

Step 3

**read_file("main.rs")**

读取 main.rs，版本 V2

3,400 tokens

~~main.rs V1 — 3,200 tokens~~

剪裁

main.rs V2 — 3,400 tokens

保留

这里不需要 LLM 判断，因为 V1 已经不是当前版本。

可以在 Context Manager 中维护一个资源索引：

```
struct ResourceIndex {
    versions: HashMap<PathBuf, String>,
    references: HashMap<PathBuf, Vec<MessageId>>,
}
```

每次读取文件时记录文件内容的 hash：

```
fn on_file_read(path: &Path, content: &str) {
    let version = hash(content);

    context.register_resource(
        path,
        version,
        current_message_id,
    );
}
```

每次文件修改成功后：

```
fn on_file_changed(path: &Path, new_version: &str) {
    for entry in context.find_by_resource(path) {
        if entry.version != new_version {
            entry.status = ContextStatus::Stale;
        }
    }
}
```

下一次构建上下文时，就可以优先剪裁 `Stale` 状态的内容。

但需要注意几个细节：

- 文件路径需要归一化，避免 `./src/main.rs` 和 `src/main.rs` 被视为两个资源。
- 不仅 `edit_file` 会修改文件，`bash`、`git checkout`、`cargo fmt` 等操作也可能修改文件。
- 旧代码有时仍然具有参考价值，例如分析修改前后的行为差异，因此应当允许从归档恢复。
- 文件部分读取时，版本和行范围都需要记录。

建议使用文件内容 hash 作为版本标识，而不是仅依赖修改时间。

### **2. 已经读取过的旧文件：基于覆盖机制**

这种情况和上一种不同，文件没有发生变化，只是被重复读取了。

例如：

```
Step 1: read_file("main.rs", 1, 100)
Step 5: read_file("main.rs", 1, 200)
Step 9: read_file("main.rs", 1, 300)
```

如果文件版本一致，那么：

文件读取范围

Step 1 · Lines 1–100

已覆盖

Step 5 · Lines 1–200

已覆盖

Step 9 · Lines 1–300

保留

Line 1Line 300

前两次读取的内容已经被第三次读取完整覆盖。

判断条件：

```
fn is_superseded(
    old: &FileRead,
    new: &FileRead,
) -> bool {
    old.path == new.path
        && old.version == new.version
        && new.start_line <= old.start_line
        && new.end_line >= old.end_line
}
```

满足条件就标记：

```
old.status = ContextStatus::Superseded;
```

这种剪裁的风险非常低，因为删除的信息仍然存在于后续上下文中。

但如果读取范围是：

```
read_file("main.rs", 1, 100)
read_file("main.rs", 80, 200)
```

就不能直接删除第一条，因为其中的 1～79 行并没有被覆盖。

第一版实现只处理完整覆盖即可，不必急于实现部分重叠的内容合并。

### **3. 重复的 grep 搜索结果：基于指纹去重**

例如 Agent 反复搜索：

```
rg "ContextManager" src/
```

第一次返回 2,000 tokens，第二次又返回完全相同的结果。

这种情况下，只需要计算指纹。

```
struct SearchFingerprint {
    tool_name: String,
    arguments_hash: String,
    result_hash: String,
    workspace_revision: u64,
}
```

去重逻辑：

```
fn is_duplicate(
    old: &SearchFingerprint,
    new: &SearchFingerprint,
) -> bool {
    old.tool_name == new.tool_name
        && old.arguments_hash == new.arguments_hash
        && old.result_hash == new.result_hash
}
```

如果相同，就将旧结果标记为 `Superseded`。

除了 grep，这个机制还适用于：

| 工具            | 去重依据           |
| ------------- | -------------- |
| `grep` / `rg` | 参数 + 结果 hash   |
| `list_files`  | 路径 + 结果 hash   |
| `read_file`   | 路径 + 版本 + 行范围  |
| `git diff`    | 参数 + diff hash |
| `git status`  | 参数 + 输出 hash   |
| `glob`        | 搜索条件 + 结果 hash |

需要注意，不能仅仅因为两次命令相同就认为结果相同。中间可能发生了文件修改。

### **4. 大量成功测试日志：基于结构化结果剪裁**

假设 Agent 执行：

```
cargo test
```

返回：

```
running 128 tests
test context::tests::test_read ... ok
test context::tests::test_write ... ok
test context::tests::test_prune ... ok
...
test result: ok. 128 passed; 0 failed
```

这类信息可能占据几千甚至几万 tokens，但真正有价值的信息很少。

可以在工具层直接解析：

```
struct TestResult {
    command: String,
    exit_code: i32,
    passed: usize,
    failed: usize,
    skipped: usize,
    duration_ms: u64,
    workspace_revision: u64,
    raw_output_id: String,
}
```

发送给 LLM 的内容变为：

```
{
  "command": "cargo test",
  "exit_code": 0,
  "passed": 128,
  "failed": 0,
  "duration_ms": 2340,
  "workspace_revision": 12,
  "raw_output_id": "output_028"
}
```

原始测试日志（假设）

# **8,000**

tokens

结构化测试结果（假设）

# **100**

tokens

严格来说，这已经属于**规则化压缩（Deterministic Compression）**，而不是纯剪裁。

不过它不需要调用 LLM，而且能够在工具返回结果时直接完成，不需要等到上下文空间不足。

对于测试失败的情况，则应该保留：

- 失败的测试名称。
- Assertion 信息及预期值和实际值。
- Stack trace。
- 相关编译错误和警告。
- 原始输出的引用。

不能仅仅保留 exit code。

### **5. 过期测试结果：基于工作区版本**

假设 Agent 的执行过程是：

```
Step 1: cargo test → FAILED
Step 2: edit_file("main.rs")
Step 3: cargo test → FAILED
Step 4: edit_file("main.rs")
Step 5: cargo test → PASSED
```

可以维护一个工作区版本号：

```
struct WorkspaceState {
    revision: u64,
}
```

每次检测到工作区发生修改：

```
workspace.revision += 1;
```

每次执行测试，记录当前 revision：

| Step | 测试结果   | Revision | 状态   |
| ---- | ------ | -------- | ---- |
| 1    | FAILED | 1        | 历史结果 |
| 3    | FAILED | 2        | 历史结果 |
| 5    | PASSED | 3        | 当前结果 |

当最新版本的同一组测试通过后，之前的失败日志就可以成为剪裁候选。

但必须确认测试范围一致。例如：

```
cargo test
```

失败后，仅仅执行：

```
cargo test test_prune
```

成功，并不意味着之前所有的失败都已经解决。

历史失败日志中有价值的诊断信息，也应该先进入 Task State 或 Memory，再进行剪裁。

### **6. 已经完成的任务阶段：基于任务生命周期**

前面几种剪裁都是针对单条工具结果的。

如果你的 Agent 有任务规划能力，还可以按照任务阶段进行批量剪裁。

例如：

**Phase 1 — Explore**

已完成

读取目录、搜索代码、分析项目结构

18,000 tokens

**Phase 2 — Design**

已完成

分析问题、确定实现方案

6,000 tokens

**Phase 3 — Implement**

进行中

修改代码、解决编译问题

12,000 tokens

**Phase 4 — Verify**

未开始

运行测试、检查回归

当 Explore 阶段结束时，可以将已经确认不再需要的搜索结果、目录列表、旧代码内容批量移出 Active Context。

但 Explore 阶段得到的结论，例如：

```
findings:
  entrypoint: src/main.rs
  context_manager: src/context/manager.rs
  message_storage: src/session/history.rs

decisions:
  - Keep original message history immutable
  - Apply pruning only to active context

unresolved:
  - Provider-specific message validation
```

必须保留。

这种方式需要 Agent 有相对明确的任务状态管理。如果 Visp 目前没有可靠的阶段划分，我建议暂时不实现这一种，因为任务阶段结束不代表该阶段的信息不再有用。

## **三、真正执行剪裁时，Message 应该如何修改？**

这里有一个非常重要的技术问题。

**不要直接删除 Tool Result 对应的 Message。**

假设原始上下文是：

```
[
  {
    "role": "assistant",
    "tool_calls": [
      {
        "id": "call_001",
        "function": {
          "name": "read_file",
          "arguments": "{\"path\":\"main.rs\"}"
        }
      }
    ]
  },
  {
    "role": "tool",
    "tool_call_id": "call_001",
    "content": "... 5000 tokens of source code ..."
  }
]
```

如果直接删除第二条消息，可能导致 Tool Call 和 Tool Result 无法配对，违反模型 API 的消息格式要求。

正确的方式是保留消息结构，替换结果内容。

```
{
  "role": "tool",
  "tool_call_id": "call_001",
  "content": "[Pruned: outdated file content. Path: main.rs. Re-read if needed.]"
}
```

这样既减少了 token，又让 LLM 知道自己曾经执行过这个操作。

Anthropic 官方的 Context Editing 也采用类似的方式：保留工具交互结构，用简短的占位文本替换旧工具结果。

[image](https://www.google.com/s2/favicons?domain=https://platform.claude.com\&sz=32)

Claude Platform Docs+1



我建议为不同的剪裁原因使用不同的占位符：

| 剪裁原因 | 占位符                                 |
| ---- | ----------------------------------- |
| 文件过期 | `[Pruned: stale file content]`      |
| 重复读取 | `[Pruned: superseded by call_008]`  |
| 重复搜索 | `[Pruned: duplicate search result]` |
| 历史日志 | `[Pruned: archived output_028]`     |
| 任务完成 | `[Pruned: completed task phase]`    |
| 超出预算 | `[Pruned: context budget limit]`    |

还可以提供一个工具：

```
restore_context(entry_id)
```

让 Agent 在必要时恢复历史内容。

不过恢复出来的旧文件内容必须明确标记为历史快照，不能让模型误认为是当前代码。

## **四、我建议采用事件驱动的剪裁架构**

不应该在每次推理之前重新遍历所有消息，重新判断每条消息是否有效。

可以在 Agent 执行工具的过程中，持续维护上下文状态。

事件类型可以定义为：

```
enum ContextEvent {
    ToolCompleted {
        call_id: String,
        tool_name: String,
    },

    FileChanged {
        path: PathBuf,
        old_version: String,
        new_version: String,
    },

    WorkspaceChanged {
        revision: u64,
    },

    TaskCompleted {
        task_id: String,
    },

    PhaseCompleted {
        phase_id: String,
    },
}
```

整个过程类似于缓存失效机制。

工具执行器负责产生事件，Context Index 负责维护信息有效性，Pruning Engine 负责决定什么时候真正执行剪裁。

**信息失效和执行剪裁应该是两个独立的操作。**

## **五、剪裁策略应该做成可插拔的**

如果用 Rust 实现，我建议定义一个 `PruningStrategy` trait。

```
trait PruningStrategy: Send + Sync {
    fn name(&self) -> &'static str;

    fn evaluate(
        &self,
        context: &ContextSnapshot,
    ) -> Vec<PruningCandidate>;
}
```

候选对象：

```
struct PruningCandidate {
    entry_id: String,
    reason: PruningReason,
    estimated_saved_tokens: usize,
    priority: u32,
}
```

剪裁原因：

```
enum PruningReason {
    StaleResource,
    Superseded,
    Duplicate,
    ObsoleteTestResult,
    CompletedPhase,
    BudgetExceeded,
}
```

然后实现多个 Strategy：

```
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

这样每种剪裁机制都可以独立测试、独立配置、独立启用。

Strategy 只负责提出候选，不应该直接修改 Message History。

最终由 Pruning Engine 统一去重、检查保护规则、计算 token 收益并生成剪裁计划。

## **六、剪裁优先级应该如何设计？**

并不是所有可以剪裁的内容都应该立刻剪裁。

我建议按照信息丢失风险排序。

| 优先级 | 剪裁策略         | 风险 | 需要 LLM |
| --- | ------------ | -- | ------ |
| 100 | 完全重复的工具结果    | 极低 | 否      |
| 95  | 被完整覆盖的文件读取   | 极低 | 否      |
| 90  | 已失效的文件内容     | 低  | 否      |
| 85  | 已结构化保存的成功日志  | 低  | 否      |
| 70  | 已被新测试替代的历史日志 | 中低 | 否      |
| 50  | 已完成阶段的工具结果   | 中  | 不一定    |
| 30  | 长时间未使用的工具结果  | 中高 | 否      |
| 10  | 基于语义相关性的剪裁   | 较高 | 视实现而定  |

这里的优先级是我建议的初始设计值，不是行业标准。

不建议第一版就使用 Embedding 或 LLM 对每条消息进行相关性评分。因为 Coding Agent 中相当一部分冗余信息可以通过确定性规则识别。

## **七、什么时候真正执行剪裁？**

如果每次发现失效信息就立即剪裁，很可能导致 Prompt Cache 频繁失效。

因此我建议采用延迟剪裁（Lazy Pruning）。

```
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

### **剪裁调度模拟器**

假设触发阈值为 60%，目标为 40%，最小回收量为 4,096 tokens。有效上下文预算

32K100K200K

当前上下文占用

**68%**

可回收的上下文

**24%**

剪裁前

剪裁后

释放 tokens

# **24,000**

剩余上下文

# **44,000**

执行剪裁，但可回收内容不足以达到目标，需要考虑压缩。

Anthropic 官方也提供了类似的最小清理量参数 `clear_at_least`，用于避免少量剪裁造成不划算的缓存失效。

[image](https://www.google.com/s2/favicons?domain=https://platform.claude.com\&sz=32)

Claude Platform Docs+1



不过具体阈值应该结合模型供应商的缓存计费方式进行调整。

## **八、哪些东西实际上无法通过规则判断？**

这个边界很重要。

| 判断问题            | 确定性规则能否解决 |
| --------------- | --------- |
| 文件是否已经被修改       | 能         |
| 两次工具输出是否相同      | 能         |
| 文件读取范围是否被覆盖     | 能         |
| 测试是否通过          | 能         |
| 测试结果是否对应当前版本    | 能         |
| 旧文件内容是否还有参考价值   | 无法完全判断    |
| 某条错误信息以后是否有用    | 无法完全判断    |
| 某个技术方案为什么被放弃    | 很难        |
| 某段历史分析是否与后续任务有关 | 很难        |

后面这几种才是真正需要上下文压缩、语义分析或者 Memory 机制介入的地方。

所以我不建议追求一个能够精确判断所有信息价值的剪裁器，这样很容易把 Context Manager 本身做成另一个 Agent，反而增加成本和复杂度。

## **九、Visp 第一版应该实现哪些功能？**

考虑到你之前比较关注 Coding Agent 的正确性和 token 消耗，我建议第一版只实现以下五个模块。

| 模块                        | 实现难度 | 预期收益 |
| ------------------------- | ---- | ---- |
| Tool Result Clearing      | 低    | 高    |
| Duplicate Detection       | 低    | 中    |
| Resource Version Tracking | 中    | 高    |
| File Read Coverage        | 低    | 中高   |
| Structured Tool Output    | 中    | 高    |

暂时不做语义相关性剪裁、自动任务阶段剪裁和基于 LLM 的重要性评分。

最终 Agent Loop 可以设计成：

```
loop {
    // 1. 获取当前上下文状态
    let snapshot = context.snapshot();

    // 2. 生成剪裁计划
    let plan = pruning_engine.evaluate(&snapshot);

    // 3. 判断是否值得执行
    if pruning_engine.should_apply(&plan) {
        context.apply_pruning(plan);
    }

    // 4. 剪裁后仍然超出预算，再执行压缩
    if context.needs_compression() {
        context.compress().await?;
    }

    // 5. 构建模型所需的消息格式
    let messages = context.build_messages();

    // 6. LLM 推理
    let response = llm.chat(messages).await?;

    // 7. 执行工具并更新资源索引
    let events = executor.execute(response).await?;
    context.handle_events(events);
}
```

以上是架构示意代码，并非针对 Visp 当前源码编写或验证过的实现。实际接入时还需要处理不同模型供应商的消息格式、签名推理块、并行工具调用以及外部文件修改检测。

**整个设计最核心的思想是：把 Coding Agent 的上下文管理当作一个缓存管理系统来做。**

对应关系非常清晰：

| 传统缓存系统              | Agent 上下文系统         |
| ------------------- | ------------------- |
| Cache Entry         | Context Entry       |
| Cache Invalidation  | 上下文失效               |
| Cache Eviction      | 上下文剪裁               |
| Cache Deduplication | 上下文去重               |
| Cache Capacity      | Token Budget        |
| Persistent Storage  | Message Archive     |
| Cache Reload        | Context Restore     |
| Data Compression    | Context Compression |

这样，上下文剪裁就不再是一个依赖 LLM 的模糊语义问题，而是在相当程度上变成了一个可以确定性执行、可以单元测试、可以量化评估的工程问题。