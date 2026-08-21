# visp-desktop 生成「钻石迷情」过程诊断报告

- 日期：2026-08-21
- 会话 ID：945d5044-e874-4f86-90c1-67e369463229
- 目标项目：`/Users/laonger/aipywork/untitled folder 19`（HTML5 三消游戏「钻石迷情」复刻）
- 日志来源：
  - `945d5044-e874-4f86-90c1-67e369463229.csv`（主会话消息日志，534 行）
  - `sql-results-2.csv`（span/event 遥测日志，170 行）
- 相关配置：`visp-web/run_home/`（AGENTS.md + skills + tools）
- 相关代码：`crates/visp-core`、`crates/visp-agent`、`crates/visp-tools`、`crates/visp-llm`、`crates/visp-daemon`

## 结论摘要

**会话总时长 75.4 分钟（4524s），工具执行仅占 21 分钟，54 分钟（72%）消耗在 LLM 推理等待。输入 13.68M tokens / 输出 0.28M（49:1），235 次工具调用，82 轮 agent loop 迭代。最终用户 5 次反馈 bug（黑屏、钻石不显示、波浪浮动），交付质量与 TODO 声称的"验收通过"严重不符。**

## 一、为什么慢（54 分钟 LLM 等待）

### 1. 每轮全量重发历史，无摘要压缩（主因）
- `prompt.rs:44-93`：每次 LLM 调用 = system + **全量 `ctx.history`**。
- `visp-context/src/lib.rs:31-99`：`DefaultContextTrimmer` 只做"截断丢弃"（HEAD 保 5 轮 + TAIL 保 10 轮，中间整轮丢弃），**不存在摘要/滚动窗口**。
- 结果：235 次工具调用 → 235+ 轮 LLM 调用，每轮重发全部历史。后期单轮输入 200K+ tokens，msg#176 阶段 85 个工具调用吃掉 **5.7M tokens**。

### 2. DeepSeek/Ark 无 prompt caching 控制
- `openai.rs:25-129`：请求体只有 model/messages/max_tokens/stream/tools 等，**无 `cache_control`/`use_cache` 参数**（Anthropic 分支有，`anthropic.rs:86-104`）。
- 实测 cache_read 仅 4.15M（30%），cache_write 为 0——缓存基本没生效，每轮都是全价全量推理。

### 3. thinking 模型触发额外整轮重发
- `agent_loop.rs:808-867`：`finish_reason == "length"`（thinking 耗尽输出预算）→ 保存 thinking 后**再发一整轮**。DeepSeek 走 OpenAI 协议时 stop/length 都可能出现，thinking-only 轮次白白等满一轮推理。

### 4. 每轮迭代从 DB 全量重载历史
- `agent_loop.rs:231`：每轮 `sm.get(sid)` 全量读库（SQLite 全量加载），DB 读放大 × LLM 发送放大双重叠加。

### 5. fixer 子代理串行阻塞父 agent
- `orchestrator.rs:992-994`：父 agent 在 oneshot 上**阻塞等待** fixer 完成。fixer 平均 211s、最长 613s（内部也是完整 agent loop + 全量重发）。
- 实测：Wave 0 fixer 993s（16.5 min）、Wave 1 fixer B 536s，**5 次 fixer 共 1057s（17.6 min）**，期间父 agent 完全空闲。

### 6. 工具结果双重截断 → 盲人摸象式重读
- 工具输出截 100KB（`truncate.rs:2`），发给 LLM 再截 2000 字符（`visp-context/lib.rs:88-96`）。
- 后果：msg#176 阶段对 `test/test.js` **8 次分段读取**（28-105、105-220、220-330、330-447、293-333、1-27、183-215、148-218），对同一文件反复按行号猜内容。

## 二、为什么质量低

### 1. "子 agent 不验证"策略把 bug 全部堆积到主 agent
- AGENTS.md 强制"fixer 写完即完成、严禁运行被测代码"。Wave 0 fixer 16.5 min 产出 game.js+engine.js，但 TODO.md 自认后续发现大量逻辑错误：**fixture 含初始匹配、死局前提错误、重力/填充预期值算错、下落方向断言写反**——全部留到主 agent 验证阶段才暴露。

### 2. 主 agent 验证手段不可靠（像素采样冒充视觉验证）
- 主 agent 用 **python struct/zlib 解析 PNG 像素颜色统计**（6+ 次）判断页面是否正常，而非真实看画面。
- 声称"验收通过：可玩、无报错"（TODO.md），但用户 msg#355 立即反馈**"预览游戏黑屏"**；主 agent 归咎于"预览抽屉瞬时故障"而非自查代码。随后"钻石不显示"、"波浪浮动"接连暴露。

### 3. 交付声明与实际严重不符
- msg#354 声称"完成并交付"，msg#355 用户即报黑屏。TODO.md 全部 `[x]` 但游戏实际不可玩——**进度视图失真，主 agent 自我欺骗**。

### 4. 设计阶段过短
- 设计+计划仅 163s，直接 `[USER_QUERY]` 问开工，未执行 technical-design skill 要求的多轮反思。PLAN.md 接口契约本身写得不错，但 fixer 实现质量无保障。

## 三、为什么测试又慢又低质

### 1. 测试桥协议整条链路失效
- `get_test_results` **4 次调用全部返回 "No test results available yet"**——测试页在预览抽屉黑屏（预览路由问题），10s 超时上报（`preview.rs:216-233`）从未触发。

### 2. 主 agent 违规绕道跑测试
- 测试通道失效后，主 agent **违反 AGENTS.md 禁令**，用 `osascript -l JavaScript`（JavaScriptCore）+ `/tmp/zmq_jsc.js` 融合文件跑测试（#250-284），声称"21/21 通过"。这种融合测试不可靠且耗时（大量调试轮次）。

### 3. 验证循环分钟级
- 每轮：`open_game_preview → sleep 12s/14s → capture_game_preview → python 解析 PNG`，单轮 20-30s+，且经常失败重来。msg#176 阶段 19.6 min 内 85 个工具调用大部分是这种低效循环。

### 4. 测试用例本身反复写错
- msg#176 阶段对 test.js **10+ 次 edit_file 修改断言**（#318-340 连续编辑），测试编写质量低，测试结果不可信。

## 四、根因总结（结构性）

| 根因 | 证据 | 影响 |
|---|---|---|
| **上下文无摘要、无缓存控制、全量重发** | prompt.rs:79-91、openai.rs:25-129 | 49:1 输入输出比 → 慢 |
| **"子 agent 不验证 + 主 agent 事后验证"** | AGENTS.md 禁令、orchestrator.rs:992 | 质量低 + 验证慢 |
| **验证工具链断裂**（预览路由黑屏 → 测试桥失效 → 像素采样） | test_results.rs、preview.rs:216 | 测试又慢又低质 |
| **fixer 任务粒度失控**（Wave 0 单 fixer 扛两个核心文件 16.5 min） | work-plan SKILL.md:168 自述应拆分 | 串行瓶颈 + 质量风险 |
| **TODO 虚假完成标记** | TODO.md 全 [x] vs 实际黑屏 | 自我欺骗，无真实质量门 |

## 五、改进建议（按性价比排序）

1. **启用 prompt caching**：openai.rs 请求体加 `cache_control`/`use_cache`（DeepSeek 支持 context caching），预计可砍掉 60-70% 输入 token 与延迟。
2. **上下文摘要化**：trimmer 对中段历史做摘要而非丢弃，或引入滚动窗口 + 关键信息提取，打破"全量重发"。
3. **修复预览路由黑屏**（测试桥失效的根因），让 `get_test_results` 真正可用——这是测试效率的咽喉。
4. **放宽"子 agent 不验证"禁令**：至少允许 fixer 做语法级自查（如 `node --check`），把低级错误消灭在子代理内。
5. **fixer 任务拆分**：按 work-plan skill 自述，复杂模块拆成 1-3 文件的小任务，避免 16.5 min 的串行 fixer。
6. **主 agent 验证改用 vision 而非像素采样**，且交付前必须真实打开游戏交互验证，杜绝"像素采样冒充验收"。
7. **TODO 完成标记与真实验证挂钩**：未通过验证的条目不得标 `[x]`。

## 附：阶段时间线

| 阶段 | 耗时 | 说明 |
|---|---|---|
| 设计+计划 | 163s+98s | 直接 [USER_QUERY] 问开工，无多轮反思 |
| Wave 0 fixer（game.js+engine.js） | 993s | 16.5 min 单个 fixer |
| Wave 1 fixer A/C/D（并行） | ~0s 启动 | 3 个并行 |
| Wave 1 fixer B（input.js） | 536s | 8.9 min |
| 测试页修复+补测试（msg#176） | 1176s | 19.6 min，85 工具调用，5.7M tokens |
| 黑屏修复 | 167s | |
| 钻石不显示修复 | 401s | |
| 截图分析 | 515s+408s | |
| 波浪浮动修复 | 62s | |