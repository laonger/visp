# visp 工作计划：存量会话 system prompt 模板启动刷新

> 设计文档：`docs/design/2026-12-13-system-prompt-template-refresh-design.md`
> 目标：daemon 启动时把存量主会话的 `system_prompt_template` 对齐到"当前会加载到的模板"，使内置默认 prompt 的演进能作用于老会话。

## 概述

三个子步骤，全部串行（后者依赖前者）：

1. **visp-db**：`SessionRepo` 新增单列更新方法（不触碰 `updated_at`）；
2. **visp-db**：刷新函数（判定规则 + 逐会话容错）+ `SqliteSessionStore` 薄封装；
3. **visp-daemon**：启动序列 8.7.6 挂接（open 与 `from_config` 之间，同步执行）。

**关键代码事实**（已核实）：
- `SqliteSessionStore` 私有持有 `conn: Mutex<rusqlite::Connection>`（`visp-db/src/store.rs:18-19`），repo 方法是接收 `&Connection` 的静态函数 → 刷新逻辑放 visp-db，main.rs 只调 store 方法
- visp-db 已依赖 visp-config（`store.rs:25` 用 `expand_home`），刷新函数可直接调 `load_system_prompt_template`
- `SessionRepo::list_by_project(conn, project_path)` 已存在（`session_repo.rs:89`），SELECT 列含 `system_prompt_template` 与 `parent_id`
- `SessionRepo::update`（`session_repo.rs:127-128`）无条件刷 `updated_at` → 不可复用，须新增单列方法
- 挂接点：`visp-daemon/src/main.rs:584-608`，store 在约 587 行 `open` 后立即 move 进 `SnapshotDeps::from_config`（约 593 行）→ 刷新必须插在两者之间
- 判定规则（设计 §3.1）：空模板 → 刷新；`stored.starts_with(&loaded)` → 跳过；否则 → 刷新。范围过滤：sqlite driver + `project_path == working_dir`（沿用 resume 的 `-p` 匹配口径）+ `parent_id` 为空

---

## 步骤 1：repo 单列更新方法（visp-db）

### 1a：`SessionRepo::update_system_prompt_template`

#### 🔴 红 — 测试（`session_repo_tests.rs`）

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | 更新生效 | 更新已有会话模板 → affected=1，`get` 读回新模板 |
| 2 | `updated_at` 不变 | 记录更新前 `updated_at`，更新后断言相等（验收标准 6） |
| 3 | 其他列不受扰 | 更新后 config/status/approved_tools 等列与更新前一致 |
| 4 | 不存在的 id | 更新不存在的 session_id → affected=0，不报错 |

#### 🟢 绿 — 实现
- `session_repo.rs` 新增 `pub fn update_system_prompt_template(conn: &Connection, session_id: &str, template: &str) -> Result<usize>`
- SQL 仅 `UPDATE session SET system_prompt_template = ?2 WHERE id = ?1`，返回 affected rows；**不**触碰 `updated_at`

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo clippy -p visp-db -- -D warnings`

#### 📦 提交
`feat(visp-db): SessionRepo 单列更新 system_prompt_template（不触碰 updated_at）`

---

## 步骤 2：刷新函数 + store 薄封装（visp-db）

### 2a：刷新函数 `refresh_system_prompt_templates`

#### 🔴 红 — 测试（新文件 `prompt_refresh_tests.rs` 或 `session_repo_tests.rs` 追加）

测试基建：`open_in_memory()` + `sample_session` 变体（可指定 template/parent_id/project_path）；项目自定义文件用 tempdir 构造 `.visp/system-prompt.md`，`load_system_prompt_template` 按真实优先级解析。

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | base 过期 → 刷新 | 主会话模板 = 旧默认 + appendix（非 loaded 前缀）→ 写回为 loaded，report.refreshed=1（验收 1、2） |
| 2 | base 未变 + appendix → 跳过 | 模板 = loaded + appendix（loaded 为前缀）→ 零写回，report.refreshed=0（验收 3） |
| 3 | 空模板 → 刷新 | 模板为 `""` → 写回 loaded，不被前缀判定跳过（验收 1 边界） |
| 4 | 子会话 → 不刷新 | `parent_id=Some` 且模板过期 → 不写回，模板原样（验收 4） |
| 5 | project_path 不匹配 → 不刷新 | 会话 project_path ≠ working_dir → 不参与（范围过滤） |
| 6 | 自定义文件修改 → 跟随 | tempdir 项目文件内容变更 → 会话模板跟随新内容（验收 5） |
| 7 | 自定义文件删除 → 回落默认 | 删除 tempdir 项目文件 → 会话模板回落内置默认（验收 5） |
| 8 | 幂等 | 连跑两次，第二次 refreshed=0、零写回 |
| 9 | report 统计正确 | 多会话混合场景：scanned / refreshed / skipped 计数准确 |

#### 🟢 绿 — 实现
- visp-db 新增 `prompt_refresh.rs`（或并入 store.rs，视代码组织惯例）：`pub fn refresh_system_prompt_templates(conn: &Connection, working_dir: &Path) -> Result<RefreshReport>`
- `RefreshReport { scanned, refreshed, skipped }`
- 流程：`list_by_project(conn, working_dir)` → 过滤 `parent_id.is_none()` → 对每个会话 `load_system_prompt_template(&session.project_path)` → 判定（空/前缀/否则）→ 需要时调 `update_system_prompt_template` → 单会话失败仅 warn 并继续（逐会话容错，设计 §3.2）
- 路径口径：`working_dir` 与 `project_path` 的比较沿用 resume `-p` 匹配的规范化方式，不新造比较逻辑

### 2b：`SqliteSessionStore` 薄封装

#### 🔴 红 — 测试

| # | 测试用例 | 简明描述 |
|---|---|---|
| 1 | store 方法透传 | `open_in_memory` 的 store 调用刷新方法，结果与直连 conn 一致 |

#### 🟢 绿 — 实现
- `store.rs` 新增 `pub fn refresh_system_prompt_templates(&self, working_dir: &Path) -> Result<RefreshReport>`：lock conn → 委托 2a 的函数

#### 🧪 测试 → 🔍 类型检查
`cargo test -p visp-db && cargo clippy -p visp-db -- -D warnings`

#### 📦 提交
`feat(visp-db): 启动时存量主会话 system prompt 模板刷新（前缀判定 + 逐会话容错）`

---

## 步骤 3：daemon 启动挂接（visp-daemon）

### 3a：8.7.6 挂接刷新

#### 🔴 红 — 测试
无独立单测（main.rs 装配代码，行为由步骤 2 单测覆盖 + 手动验证兜底）：

| # | 验证方式 | 简明描述 |
|---|---|---|
| 1 | 编译 + 全量测试 | `cargo test --workspace && cargo clippy --workspace -- -D warnings` |
| 2 | 手动验证 | 人工构造旧模板会话（直接改 `~/.visp/data/visp.db`），启动 daemon，确认模板被刷新、`prompt_snapshot` 表新增记录、启动日志含刷新计数（验收 1、7、8） |

#### 🟢 绿 — 实现
- `main.rs` 8.7.6：在 `SqliteSessionStore::open` 成功后、构造 `SnapshotDeps::from_config` **之前**，同步调用 `store.refresh_system_prompt_templates(&cwd)`
- 失败仅 `tracing::warn!`，不阻塞启动；成功记 `tracing::debug!`（"refreshed N system prompt templates"，验收 3 的生产观测口径）
- memory driver 不进此分支（现有 `if config.storage.driver == "sqlite"` 守卫天然覆盖，验收 8）

#### 🧪 测试 → 🔍 类型检查
`cargo test --workspace && cargo clippy --workspace -- -D warnings`

#### 📦 提交
`feat(daemon): 启动时刷新存量主会话 system prompt 模板（先刷新后快照捕获）`

---

## Wave 并行策略

无并行：1a → 2a → 2b → 3a 严格串行（每步依赖前一步的产出）。预计单 Wave 工作量，半天内完成。

## 依赖关系总览

```
1a repo 单列方法 (visp-db)
   └→ 2a 刷新函数 (visp-db, 依赖 1a 的方法)
        └→ 2b store 薄封装 (visp-db, 依赖 2a)
             └→ 3a main.rs 挂接 (visp-daemon, 依赖 2b)
```

## 测试覆盖汇总

| 步骤 | 模块 | 测试用例数 | 覆盖验收标准 |
|---|---|---|---|
| 1a | visp-db session_repo | 4 | 6 |
| 2a/2b | visp-db prompt_refresh | 10 | 1、2、3、4、5、8（幂等） |
| 3a | visp-daemon main.rs | 编译 + 手动 | 1、3、7、8 |

## 备注

- **明确不做**（设计 §5）：版本号/schema 迁移、子会话刷新、memory driver、reload 路径刷新（Q1 开放问题）、运行中会话刷新、appendix 历史存量清理。
- **验收标准 2 的"appendix 补回"**：由既有 orchestrator 每回合追加机制保证（`orchestrator.rs:629`），不在本计划测试范围内，手动验证时顺带确认。
- **逐会话容错**（设计 §3.2）难以在单测中模拟 UPDATE 失败，靠实现时 code review 保证"失败仅 warn 并继续"的控制流。
- 手动验证用真实 DB（`~/.visp/data/visp.db`）前先备份；`~/.visp/visp.db` 是 0 字节空文件，勿混淆。
