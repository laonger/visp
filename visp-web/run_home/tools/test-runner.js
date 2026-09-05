/**
 * visp 标准测试运行器模板（run_home/tools/test-runner.js）
 *
 * Wave 0 生成 test/runner.js 时**直接复制本文件**，不要重写——历史教训：主 agent 重写 runner
 * 常漏掉「测试结果上报协议」（历史上 runner 跑完测试未调 __vispReportTestResults）。
 *
 * 协议（testing 技能「测试结果上报协议」）：
 * - 测试页必须调用 window.__vispReportTestResults({passed, failed, details}) 上报结果
 * - TEST_BRIDGE 注入该函数（daemon preview 路由）；10s 无主动上报则自动兜底 timeout
 * - 2s 兜底定时器：即使测试中途异常退出也能回传已收集结果（幂等：重复调用只上报一次）
 */

const results = { passed: 0, failed: 0, details: [] };
let currentGroup = '';

export function describe(name, fn) {
  currentGroup = name;
  fn();
}

export function test(name, fn) {
  try {
    fn();
    results.passed++;
    console.log(`✓ ${currentGroup} > ${name}`);
  } catch (e) {
    results.failed++;
    results.details.push({ group: currentGroup, test: name, error: e.message || String(e) });
    console.error(`✗ ${currentGroup} > ${name}: ${e.message}`);
  }
}

export function assert(condition, message = 'Assertion failed') {
  if (!condition) throw new Error(message);
}

export function assertEq(actual, expected, message = '') {
  if (actual !== expected) {
    throw new Error(message || `Expected ${JSON.stringify(actual)} to equal ${JSON.stringify(expected)}`);
  }
}

export function assertNotEq(actual, expected, message = '') {
  if (actual === expected) {
    throw new Error(message || `Expected ${JSON.stringify(actual)} to not equal ${JSON.stringify(expected)}`);
  }
}

export function reportResults() {
  // details 需为字符串数组（后端 TestResults.details: Option<Vec<String>>）；
  // 对象元素格式化为 "group > test: error"，与 console.error 输出一致。
  const payload = {
    passed: results.passed,
    failed: results.failed,
    details: results.details.map(d => typeof d === 'string' ? d : `${d.group ?? ''} > ${d.test ?? ''}: ${d.error ?? ''}`),
  };
  if (typeof window !== 'undefined' && typeof window.__vispReportTestResults === 'function') {
    window.__vispReportTestResults(payload);
  }
}

export function runTests() {
  // 测试注册（describe/test 在 import 时执行），此处执行+上报
  reportResults();
  return { passed: results.passed, failed: results.failed, details: results.details };
}

// 全局暴露：模板末尾调用 run()，故必须暴露 window.run（否则 run 未定义 → 测试页崩溃，结果永不回传）
if (typeof window !== 'undefined') {
  window.run = runTests;
  // 2s 兜底上报：即使异常退出也能回传已收集结果（幂等）
  setTimeout(() => {
    reportResults();
  }, 2000);
}
