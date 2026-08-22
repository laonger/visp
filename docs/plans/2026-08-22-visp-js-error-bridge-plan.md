# visp 浏览器 JS 错误采集桥 — 实施计划

- 日期：2026-08-22
- 状态：待审核
- 关联设计：`docs/design/2026-08-22-visp-js-error-bridge-design.md`（v2，oracle 审查修订）
- 目标仓库：`/Users/laonger/Documents/Work/self/coding_agent/game/`

## 概述

按设计文档 v2 实施。全部遵循 TDD：先写测试（红）→ 最小实现（绿）→ 类型检查（clippy）→ 重构 → 提交。

## Wave 并行策略

### Wave 0：visp-core 基础（串行，其他 Wave 依赖）

| 任务 | 内容 | 测试 |
|---|---|---|
| A | `crates/visp-core/src/js_errors.rs`：`JsError` 结构（message/stack/source/line/col/error_type/count/page_url/timestamp_ms）+ `JsErrorStore`（按 message+source+line 聚合、环形 50 组）；`lib.rs` 导出 | 单测：插入/聚合（同错误 count+1 保留首错时间）/环形截断/不同错误各自成组 |

### Wave 1：路由（依赖 Wave 0）

| 任务 | 内容 | 测试 |
|---|---|---|
| B | `routes/js_errors.rs`：POST（接收 `{page_url, errors}` 聚合写入）+ GET（返回聚合错误）；`mod.rs` 注册；`AppState` 加 store 字段 | 单测：POST 后 GET 返回、聚合计数、空 store |

### Wave 2：注入（依赖 Wave 0）

| 任务 | 内容 | 测试 |
|---|---|---|
| C | `preview.rs`：`ERROR_BRIDGE_SCRIPT` 常量（捕获三类错误含 stack、本地队列 50 上限、防抖 500ms、pagehide sendBeacon flush、全 try/catch + fetch 静默 + 禁用 console.error 防自循环、session_id 占位符）；`inject_bridges` 合并函数（固定顺序 cap→err→test）；`preview_file` 调用 | 单测：注入后 HTML 含 ERROR_BRIDGE、顺序固定、占位符存在、TEST/CAPTURE 桥仍注入 |

### Wave 3：工具（依赖 Wave 0）

| 任务 | 内容 | 测试 |
|---|---|---|
| D | `visp-tools/src/js_errors.rs`：`get_browser_errors`（直读 store，格式化含 page_url/count/stack，无错误明确提示）+ 注册 | 单测：有错误格式化、空 store 提示 |
| E | `visp-tools/src/test_results.rs`：超时分支附加 JsErrorStore 内容（GetTestResultsTool 加 store 引用） | 单测：无结果但有浏览器错误时输出含错误详情 |

### Wave 4：组装（依赖 B/C/D/E）

| 任务 | 内容 |
|---|---|
| F | `main.rs`：创建 JsErrorStore、注册路由、注册工具、GetTestResultsTool 传 store 引用 |

### Wave 5：提示词联动（独立）

| 任务 | 内容 |
|---|---|
| G | `testing/SKILL.md`：黑屏/测试失败排查流程引用 `get_browser_errors` |
| H | `building/SKILL.md`：构建后黑屏排查引用 `get_browser_errors` |

### Wave 6：验证（串行）

1. `cargo test` 全绿
2. `cargo clippy -- -D warnings` 0 警告
3. `cargo fmt -- --check` 通过
4. 注入验证：确认游戏页/测试页 HTML 含 ERROR_BRIDGE（固定顺序）

## 各任务验收标准

### 任务 A（JsErrorStore）
- 红：测试断言插入/聚合/环形
- 绿：实现 JsError + JsErrorStore
- 边界：同 (message, source, line) 聚合 count+1；50 组截断最旧；不同错误独立成组

### 任务 B（路由）
- 红：POST 后 GET 返回聚合错误
- 绿：POST handler（解析 `{page_url, errors}` 合并入 store）+ GET handler
- 边界：空 body、errors 空数组、非法 JSON（4xx 宽松处理，同 test_results）

### 任务 C（注入）
- 红：注入后 HTML 含 ERROR_BRIDGE 且顺序 cap→err→test
- 绿：ERROR_BRIDGE 常量 + inject_bridges 合并 + preview_file 调用
- 边界：测试页/游戏页都注入；session_id 占位符保留（daemon 替换在任务 F 或 C 内完成）

### 任务 D（工具）
- 红：有错误格式化、空 store 提示
- 绿：get_browser_errors 直读 store
- 边界：输出含 page_url/count/stack；无错误明确提示

### 任务 E（get_test_results 增强）
- 红：无结果但有浏览器错误时输出含错误
- 绿：超时分支附加 JsErrorStore
- 边界：无浏览器错误时保持原提示

### 任务 F（组装）
- 验收：main.rs 注册齐全，编译通过

### 任务 G/H（提示词）
- 验收：黑屏/测试失败排查引用 get_browser_errors，无代码测试

## 提交策略

- 每任务独立 commit（conventional commits）：`feat(core): ...` / `feat(daemon): ...` / `feat(visp-tools): ...` / `docs(run_home): ...`
- 提交前通过该任务相关测试 + clippy

## 备注

- session_id 占位符替换在任务 C 的注入流程中完成（daemon 侧替换 `__VISP_SESSION_ID__`）
- 注入函数合并：`inject_bridges(html, session_id, is_test)` 统一处理 cap/err/test 三桥，删除 `inject_capture_bridge`/`inject_test_bridge` 单独函数（保持现有测试兼容或更新）
- 不修改 TEST_BRIDGE/CAPTURE_BRIDGE 脚本内容（外科手术原则）