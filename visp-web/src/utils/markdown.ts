import { init, renderToHtml } from 'md4x/standalone'
import type { CodeBlock } from 'md4x'
import createDOMPurify from 'dompurify'
import hljs from 'highlight.js/lib/core'
import javascript from 'highlight.js/lib/languages/javascript'
import typescript from 'highlight.js/lib/languages/typescript'
import rust from 'highlight.js/lib/languages/rust'
import python from 'highlight.js/lib/languages/python'
import bash from 'highlight.js/lib/languages/bash'
import json from 'highlight.js/lib/languages/json'
import xml from 'highlight.js/lib/languages/xml'
import css from 'highlight.js/lib/languages/css'
import { useChatStore } from '../stores/chat'
import { useFileBrowserStore } from '../stores/fileBrowser'
import { resolveInProject } from './projectPath'

import 'highlight.js/styles/github-dark.css'

// Skip syntax highlighting for code blocks longer than this many chars.
// highlight.js is O(n) but with large constant factors; for multi-KB game
// code emitted token-by-token this dominated the streaming render cost.
const MAX_HIGHLIGHT_LENGTH = 20_000

hljs.registerLanguage('javascript', javascript)
hljs.registerLanguage('typescript', typescript)
hljs.registerLanguage('rust', rust)
hljs.registerLanguage('python', python)
hljs.registerLanguage('bash', bash)
hljs.registerLanguage('json', json)
hljs.registerLanguage('html', xml)
hljs.registerLanguage('xml', xml)
hljs.registerLanguage('css', css)

// DOMPurify instance bound to the current window/document (jsdom in tests,
// the Tauri webview in production). md4x deliberately passes raw HTML and
// javascript: URLs through, so every render output must be sanitized before
// it can be injected via v-html.
const DOMPurify = createDOMPurify(typeof window !== 'undefined' ? window : undefined)

// md4x is WASM in the browser and needs an async `await init()` before the
// synchronous `renderToHtml` works. Kick it off once at module load; until it
// resolves, renderMarkdown falls back to escaped plain text (still sanitized).
let ready = false
export const markdownReady: Promise<void> = init()
  .then(() => {
    ready = true
  })
  .catch(() => {
    // init failure keeps the safe fallback path active
  })

export function isMarkdownReady(): boolean {
  return ready
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

/// GFM 要求 table 前有空行；AI 常在段落末尾直接接 table（无空行），
/// md4x 会把整块当普通文本。这里在"表头行 + 分隔线行"前补一个空行，
/// 让 md4x 识别为表格。（代码块内出现这种 pattern 的概率极低，忽略。）
function normalizeTableBreaks(text: string): string {
  return text.replace(
    /([^\n])(\n\|[^\n|]*\|[^\n]*\n\|[\s:\-|]+\|)/g,
    '$1\n$2',
  )
}

// md4x calls the highlighter synchronously for every fenced code block and
// emits the returned string verbatim in place of its own <pre><code>.
function highlighter(code: string, block: CodeBlock): string | undefined {
  const lang = block.lang
  const language = lang && hljs.getLanguage(lang) ? lang : ''
  let highlighted: string
  // Syntax highlighting is expensive for very long code blocks (e.g.
  // generated game code). Skip it beyond a size threshold to keep the
  // UI responsive while streaming.
  if (language && code.length <= MAX_HIGHLIGHT_LENGTH) {
    try {
      highlighted = hljs.highlight(code, { language, ignoreIllegals: true }).value
    } catch {
      highlighted = escapeHtml(code)
    }
  } else {
    highlighted = escapeHtml(code)
  }
  const langClass = language ? ` class="language-${language}"` : ''
  return (
    `<pre class="code-block hljs"><button type="button" class="code-copy-btn" title="Copy">Copy</button>` +
    `<code${langClass}>${highlighted}</code></pre>\n`
  )
}

// Open all links in a new tab so the Tauri webview stays on the app page.
// md4x has no renderer hooks (markdown-it did), so this is done as a
// post-sanitize pass on the output DOM.
function openLinksInNewTab(html: string): string {
  const host = document.createElement('div')
  host.innerHTML = html
  for (const a of host.querySelectorAll('a')) {
    a.setAttribute('target', '_blank')
    a.setAttribute('rel', 'noopener noreferrer')
  }
  return host.innerHTML
}

export function renderMarkdown(text: string): string {
  if (!ready) {
    return DOMPurify.sanitize(escapeHtml(text).replace(/\n/g, '<br>'))
  }
  const raw = renderToHtml(normalizeTableBreaks(text), { highlighter })
  const sanitized = DOMPurify.sanitize(raw)
  // 段落内的单个换行 → <br>：md4x 把软换行保留为 <p> 内的 \n，而 CSS 默认
  // white-space:normal 会把 \n 折叠成空格（"吞换行"）。在 HTML 上补 <br>
  // 保留换行；CSS 保持 normal，避免 pre-line 把段落双换行放大成多余空行。
  const withBreaks = sanitized.replace(/<p>([\s\S]*?)<\/p>/g, (_m, inner: string) => {
    return `<p>${inner.replace(/\n/g, '<br>')}</p>`
  })
  return openLinksInNewTab(withBreaks)
}

export function handleCodeCopyClick(event: MouseEvent): void {
  const target = event.target as HTMLElement

  // Intercept link clicks. External protocols (http/https/mailto/tel) open in
  // a new window so the main Tauri webview never navigates away; project
  // relative links switch to the file browser and preview the target.
  const anchor = target.closest('a')
  if (anchor) {
    // 用原始 href（anchor.href 会被浏览器解析成绝对 URL）
    const href = anchor.getAttribute('href')
    if (href && /^(https?:|mailto:|tel:)/i.test(href)) {
      event.preventDefault()
      window.open(href, '_blank', 'noopener,noreferrer')
      return
    }
    if (href) {
      const chatStore = useChatStore()
      const resolved = chatStore.projectPath
        ? resolveInProject(chatStore.projectPath, href)
        : null
      if (resolved) {
        event.preventDefault()
        const fileBrowser = useFileBrowserStore()
        const name = resolved.relPath.split('/').pop() ?? resolved.relPath
        fileBrowser.openPath(resolved.relPath, name)
      }
    }
    // 未命中项目内 → 不 preventDefault（浏览器默认；因有 target=_blank 会新标签）
    return
  }

  const button = target.closest('.code-copy-btn') as HTMLElement | null
  if (!button || !navigator.clipboard) return
  const pre = button.parentElement
  const code = pre?.querySelector('code')
  const text = code?.textContent ?? ''
  const flash = () => {
    const original = button.textContent
    button.textContent = 'Copied!'
    window.setTimeout(() => {
      button.textContent = original
    }, 1500)
  }
  navigator.clipboard.writeText(text).then(flash, flash)
}
