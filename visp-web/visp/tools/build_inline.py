#!/usr/bin/env python3
"""⚠️ 已废弃（DEPRECATED）：本脚本是旧版 Python 合并打包方案，已被 `run_esbuild` 工具（esbuild IIFE 打包）取代。

- 构建一律使用 `run_esbuild` 工具（见 `building` 技能），不要使用本脚本。
- 本文件仅保留供 `crates/visp-tools` 的 `test_build_inline_end_to_end` 测试引用（验证 run_python 沙箱能力），不作为构建路径。
- 与新版方案的差异：本脚本产出 `<script type="module">` 内联（需 `window.boot = boot` 暴露），esbuild 方案为 IIFE 内联（模板自动追加 boot() 调用）。

build_inline.py — 沙箱纯计算版：将 files 字典（path -> content）中的
ES module 按依赖拓扑序合并为一个内联 <script type="module"> 的 index.html。

由 visp 的 run_python 工具执行（files 参数注入为沙箱内 `files` 字典）：
  run_python(
    files = { "js/core/types.js": "...", "js/main.js": "...", "__title__": "游戏名" },
    code  = <本脚本内容>
  )
输出：print 完整 index.html 内容（调用方用 write_file 工具写入项目根）。

与文件系统版（python3 tools/build_inline.py）的区别：
  - 无文件系统访问：模块内容来自 files 字典，路径为纯字符串操作
  - 输出为 print 而非写文件
  - 可选 "__title__" 键（不在 js/ 下）指定 <title>

背景：浏览器以 file:// 直接打开 index.html 时，外部 ES module 会被
Chromium 的 CORS 策略静默拦截（不触发 error 事件），导致黑屏。内联
module 无 src、无外部 fetch，天然免疫 CORS 与 MIME 问题。

源码代码约束（违反则构建报错）：
  - 禁用 export default（本脚本不支持 default 导出）
  - 各模块顶层声明不得重名（const/let/var/function/class）
  - 模块依赖不得成环
  - 游戏入口约定为 js/main.js 导出 boot()；构建后自动追加 boot() 调用
  - boot() 启动成功后须调用 window.__gameReady() 隐藏诊断条
"""
import re

# files = {"js/core/types.js": "export const V = 1;", ...}

IMPORT_RE = re.compile(
    r"""import\s*(?:\{([^}]*)\}|\*\s*as\s+\w+|\w+)\s*from\s*['"]([^'"]+)['"]\s*;""",
    re.S,
)


def resolve_target(from_rel, spec):
    # 纯字符串路径解析（沙箱无 os.path）
    base = from_rel.rsplit('/', 1)[0] if '/' in from_rel else ''
    parts = []
    for seg in (base + '/' + spec).split('/'):
        if seg == '..':
            if parts:
                parts.pop()
        elif seg in ('', '.'):
            continue
        else:
            parts.append(seg)
    rel = '/'.join(parts)
    if rel + '.js' in files:
        return rel + '.js'
    if rel in files:
        return rel
    raise Exception(f'cannot resolve "{spec}" from {from_rel}')


def parse_imports(src):
    return [m.group(2) for m in IMPORT_RE.finditer(src)]


def topo_sort(mods):
    order = []
    done = set()
    visiting = set()

    def visit(rel):
        if rel in done:
            return
        if rel in visiting:
            raise Exception(f'circular dependency: {rel}')
        visiting.add(rel)
        for spec in parse_imports(mods[rel]):
            visit(resolve_target(rel, spec))
        visiting.discard(rel)
        done.add(rel)
        order.append(rel)

    for rel in sorted(mods):
        visit(rel)
    return order


EXPORT_STMT_RE = re.compile(r'^\s*export\s*\{[^}]*\}\s*;?\s*$', re.M)


def strip_module_syntax(src):
    src = IMPORT_RE.sub('', src)                       # 删 import 语句
    src = EXPORT_STMT_RE.sub('', src)                  # 删尾部 export { ... }
    # export function/const/class/let/var X → 删 export 前缀
    src = re.sub(
        r'export\s+(?=async\s*(?:function|const|class|let|var)|function\s|const\s|class\s|let\s|var\s)',
        '', src,
    )
    if 'export default' in src:
        raise Exception('export default is not supported')
    return src


title = files.get('__title__', 'Web Game')
order = topo_sort(files)
inline_js = '\n'.join(
    f'/* ===== {rel} ===== */\n{strip_module_syntax(files[rel]).strip()}' for rel in order
)

html = f'''<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no, viewport-fit=cover">
  <title>{title}</title>
  <style>
    html, body {{
      margin: 0;
      height: 100%;
      background: #000;
      overflow: hidden;
      overscroll-behavior: none;
    }}
    body {{
      display: flex;
      align-items: center;
      justify-content: center;
    }}
    canvas#game {{
      display: block;          /* 尺寸由 resize() 按视口等比设置(物理=CSS,防黑屏) */
      touch-action: none;      /* 防触屏滚动/缩放 */
      image-rendering: pixelated; /* 像素风锐利缩放 */
      background: #000;
    }}
  </style>
</head>
<body>
  <!-- 诊断层(HTML 阶段生效;定位黑屏用;游戏启动后自动隐藏) -->
  <div id="diag" style="position:fixed;inset:auto 0 0 0;padding:8px 12px;background:rgba(0,0,0,.85);color:#ffd75e;font:12px/1.6 ui-monospace,Menlo,monospace;z-index:9999;white-space:pre-wrap;pointer-events:none;text-align:left;">
    页面 HTML 已加载 — 协议: <span id="diag_proto"></span> — 等待模块启动…
  </div>
  <script>
    (function () {{
      var el = document.getElementById('diag');
      var proto = document.getElementById('diag_proto');
      if (proto) proto.textContent = location.protocol + '//' + (location.host || '(file)');
      function log(msg) {{ if (el) el.textContent = msg; }}
      window.addEventListener('error', function (e) {{
        if (e && e.message) {{
          log('⛔ 错误: ' + e.message + (e.filename ? ' @ ' + e.filename + ':' + e.lineno : ''));
        }} else if (e && e.target && e.target.tagName === 'SCRIPT') {{
          log('⛔ 脚本加载失败: ' + (e.target.src || '(内联)'));
        }}
      }}, true);
      window.__gameReady = function () {{
        if (el) el.style.display = 'none';   // 启动成功 → 诊断条隐藏
      }};
    }})();
  </script>
  <canvas id="game"></canvas>
  <script type="module">
{inline_js}
/* ===== boot 入口 ===== */
boot();
  </script>
</body>
</html>
'''
print(html)