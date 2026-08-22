# visp 浏览器 JS 错误采集桥 — 设计文档（v2，含 oracle 审查修订）

- 日期：2026-08-22
- 状态：待审核
- 目标仓库：`/Users/laonger/Documents/Work/self/coding_agent/game/`
- 审查：已通过 oracle 架构审查（骨架正确，修复防抖/接口缺陷后实施）

## 1. 背景与问题

visp-desktop 内置浏览器（WebView）中运行的页面（游戏页 `index.html`、测试页 `test/test.html`）发生 JS 错误时，系统**无法结构化获取**错误信息：

| 场景 | 现状 | 缺口 |
|---|---|---|
| 测试页崩溃（如 `run is not defined`） | 错误只在测试页**上报成功时**随 payload 带回；崩溃后 agent 切走预览页面（unload 清掉 pending setTimeout）→ 错误丢失 | ❌ 崩溃+切换时拿不到错误 |
| 测试页正常但有失败用例 | TEST_BRIDGE 的 `errors` 数组（window.onerror 捕获） | ✅ 已有 |
| 游戏页黑屏 / JS 异常 | 只显示在 `#diag` 诊断条（截图可见）+ vision 猜测 | ❌ 无结构化获取 |

**核心缺口**：页面错误（尤其崩溃+页面切换场景）无法到达系统。f34 的 `run is not defined`、`Cannot destructure property 'assert' from null` 因此只能靠 vision 截图猜测，浪费大量时间。

**诊断修正（oracle）**：JS 运行时异常**不杀死事件循环**——已注册的 setTimeout 照常执行。错误丢失的真实路径是"**崩溃后 agent 切走预览页面/文件改动触发 reload → unload 清掉 pending 定时器**"，而非"崩溃本身"。因此错误桥的**根治点是 unload 时的 flush**，不是缩短防抖窗口。

## 2. 目标

1. **所有** preview 页面（游戏页 + 测试页）的 JS 错误**即时、独立**上报（不等测试完成、不依赖页面存活、unload 时也能发出）
2. 主 agent 通过工具查询最近浏览器错误（`get_browser_errors`），用于黑屏/测试失败定位
3. 复用现有模式（存储/路由/工具结构参考 TestResultsStore），保持一致性

## 3. 方案架构

```
[所有 preview HTML] ERROR_BRIDGE（轻量注入脚本）
  ├─ 捕获：window error / console.error / unhandledrejection（含 stack）
  ├─ 本地队列（上限 50 条即强制 flush）
  ├─ 防抖 ~500ms 合并；pagehide 时 navigator.sendBeacon flush（unload 可发出）
  ├─ 全 try/catch + fetch 静默 + 桥内禁 console.error（防自循环）
  └─ POST {page_url, errors:[...]} → /api/sessions/{sid}/js-errors
            │
            ▼
[daemon] JsErrorStore（session → 聚合错误组，环形上限 50 组）
            │
            ├─ GET /api/sessions/{sid}/js-errors（仅调试接口）
            ▼
[工具] get_browser_errors（直读 store，不走 HTTP）
   → 主 agent：黑屏 / get_test_results 无结果时调用
```

## 4. 组件职责

| 组件 | 位置 | 职责 |
|---|---|---|
| `JsError` 结构 | `visp-core/src/js_errors.rs` | 单条错误：message、stack、source、line、col、error_type、count（聚合次数）、page_url、timestamp_ms |
| `JsErrorStore` | 同上 | 共享存储：`HashMap<session_id, VecDeque<JsError>>`；按 (message, source, line) **聚合**（count+1，保留首错时间）；环形上限 50 组 |
| `ERROR_BRIDGE` 脚本 | `preview.rs`（或独立 js 文件 `include_str!`） | 捕获三类错误；含 stack；本地队列上限 50；防抖 500ms；pagehide sendBeacon flush；全 try/catch + fetch 静默 + 禁用 console.error（防自循环） |
| `inject_bridges` | `preview.rs` | **合并现有注入函数**为统一入口，固定顺序 **cap → err → test**；session_id 用占位符 `__VISP_SESSION_ID__` 由 daemon 替换（比浏览器侧正则稳） |
| `POST /api/sessions/{id}/js-errors` | `routes/js_errors.rs` | 接收 `{page_url, errors: [...]}`，聚合写入 store |
| `GET /api/sessions/{id}/js-errors` | 同上 | 返回该 session 聚合错误（**仅调试/前端用**，工具不依赖） |
| `get_browser_errors` 工具 | `visp-tools/src/js_errors.rs` | **直读 store**（与 get_test_results 模式一致，不走 HTTP）；格式化输出（含 page_url 标注、count）；无错误时明确提示 |
| `get_test_results` 增强 | `visp-tools/src/test_results.rs` | 超时分支（"No test results available"）**附加 JsErrorStore 内容**——工具级兜底（主 agent 不保证照提示词做） |
| 注册 | `main.rs` | 创建 store、注册路由与工具 |

## 5. 数据流

1. 页面加载：daemon 响应 HTML 时注入 ERROR_BRIDGE（cap→err→test 顺序，session_id 占位符替换）
2. 页面运行时：任意 JS 错误被捕获（含 stack），写入本地队列（上限 50 强制 flush）
3. 防抖窗口（~500ms）结束：POST `{page_url, errors}` 到 `/js-errors`
4. **页面卸载（导航/切换/reload）**：`pagehide` 触发 `navigator.sendBeacon` flush 剩余队列——unload 也能发出（真实丢失路径根治）
5. daemon：`JsErrorStore` 按 (message, source, line) 聚合（count+1），环形截断 50 组
6. 主 agent：`get_browser_errors`（直读 store）→ 格式化输出；或 `get_test_results` 无结果时自动附带错误
7. 排查流程：黑屏 / 测试无结果 → 拿真实错误（含 stack）→ 定位修复（替代 vision 猜/读 PNG）

## 6. 接口规范

### JsError 数据结构（说明性示例）

```json
{
  "page_url": "/api/sessions/xxx/preview/test/test.html",
  "error_type": "TypeError",
  "message": "Cannot destructure property 'assert' from null or undefined",
  "stack": "  at run (test.html:124:10)\n  at ...",
  "source": "http://127.0.0.1:8080/api/sessions/xxx/preview/test/test.html",
  "line": 124,
  "col": 10,
  "count": 3,
  "timestamp_ms": 1787400000000
}
```

- `source` 存**完整 URL**（兼容 blob:/data:/CDN），工具格式化时相对化（daemon 知道 project_path）
- `stack` 截断 ~2000 字符；`console.error` 传 Error 对象时取 message/stack，传字符串时 type/stack 可空
- `error_type` 从 `e.error.name` 取（可空）；`col` 可空

### 端点

- `POST /api/sessions/{id}/js-errors`：body `{"page_url": "...", "errors": [...]}`（防抖合并后 1~50 条）。返回 200。
- `GET /api/sessions/{id}/js-errors`：返回聚合错误（按时间倒序，最多 50 组）。仅调试/前端用。

### 工具 `get_browser_errors`

- 无参数；**直读 JsErrorStore**（同进程共享内存，与 get_test_results 一致）
- 输出：错误总数 + 按页面分组逐条（page_url、type、message、stack、×count）；无错误时输出"无浏览器 JS 错误记录"

### get_test_results 增强

- 无结果分支（等待满后）：错误文案附上 JsErrorStore 中该 session 的最近错误（若存在）——"测试页可能报错：<错误详情>"，主 agent 直接可见

## 7. 与现有机制的关系

| 现有机制 | 关系 |
|---|---|
| TEST_BRIDGE | 保留（负责测试结果上报）；其 errors 捕获**保留**（随测试结果原子返回）。**注意：TEST_BRIDGE 的 errors 进 TestResultsStore（随 /test/results），ERROR_BRIDGE 的错误进 JsErrorStore——两个独立通道，不冲突不去重，互补** |
| CAPTURE_BRIDGE | 保留；与 ERROR_BRIDGE 并列注入（固定顺序 cap→err→test） |
| `#diag` 诊断条 | **ERROR_BRIDGE 不写 #diag**（游戏页已有自身 error→#diag 机制，重复写会干扰截图/vision——oracle 判定为 YAGNI 砍掉） |
| get_test_results | 增强：超时分支附加 JsErrorStore 内容（工具级兜底） |
| 注入函数 | 合并为统一 `inject_bridges`（三桥一次注入，固定顺序），消除三份复制 |

## 8. 边界与限制

1. **仅 preview 页面**：错误桥只注入 daemon preview 路由服务的 HTML
2. **聚合上限**：50 组/session（环形）；桥侧本地队列 50 条强制 flush（防巨 body）
3. **错误类型覆盖**：运行时错误、console.error、unhandledrejection；**不覆盖**资源加载失败（404，不触发 error 事件）
4. **注入位置限制**：桥插在 `</head>` 前——**head 内脚本的加载期错误（语法错误/顶层 throw）发生在桥注册之前，漏捕**（游戏页/测试页脚本在 body 尾部，风险低；文档明示此限制）
5. **页面卸载**：`pagehide` + sendBeacon 保证 unload 时 flush；渲染进程崩溃/OOM 无解（无需解）
6. **跨域 iframe**：桥捕获页面自身错误；父页面（Tauri）错误不在范围
7. **session 无限增长**：与 TestResultsStore 现状一致，不引入清理钩子

## 9. 验收标准

1. `cargo test` 全绿（新增：JsErrorStore 聚合/环形截断、路由 POST/GET、工具格式化与空结果、get_test_results 超时分支附带错误）
2. `cargo clippy -- -D warnings` 0 警告、`cargo fmt --check` 通过
3. 注入验证：游戏页与测试页响应 HTML 均含 ERROR_BRIDGE（固定顺序 cap→err→test，session_id 已替换）
4. 端到端（手动）：页面制造 JS 错误 → get_browser_errors 返回（含 stack、page_url）；**页面制造错误后立即导航切换 → 错误仍上报**（sendBeacon 路径验证）
5. 提示词联动：testing/building 技能的黑屏/测试失败排查流程引用 get_browser_errors

## 10. 实施范围

- `crates/visp-core/src/js_errors.rs`（新）+ `lib.rs` 导出
- `crates/visp-daemon/src/http/routes/preview.rs`（ERROR_BRIDGE + inject_bridges 合并 + preview_file 调用）
- `crates/visp-daemon/src/http/routes/js_errors.rs`（新）+ `mod.rs` 注册
- `crates/visp-daemon/src/http/mod.rs`（AppState 加 store）
- `crates/visp-tools/src/js_errors.rs`（新）+ 注册
- `crates/visp-tools/src/test_results.rs`（超时分支附加错误）
- `crates/visp-daemon/src/main.rs`（store/路由/工具注册）
- `visp-web/run_home/skills/testing/SKILL.md`、`building/SKILL.md`（排查流程联动）

不修改：TEST_BRIDGE/CAPTURE_BRIDGE 现有逻辑、测试结果上报协议。