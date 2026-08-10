import MarkdownIt from 'markdown-it'
import hljs from 'highlight.js/lib/core'
import javascript from 'highlight.js/lib/languages/javascript'
import typescript from 'highlight.js/lib/languages/typescript'
import rust from 'highlight.js/lib/languages/rust'
import python from 'highlight.js/lib/languages/python'
import bash from 'highlight.js/lib/languages/bash'
import json from 'highlight.js/lib/languages/json'
import xml from 'highlight.js/lib/languages/xml'
import css from 'highlight.js/lib/languages/css'

import 'highlight.js/styles/github-dark.css'

hljs.registerLanguage('javascript', javascript)
hljs.registerLanguage('typescript', typescript)
hljs.registerLanguage('rust', rust)
hljs.registerLanguage('python', python)
hljs.registerLanguage('bash', bash)
hljs.registerLanguage('json', json)
hljs.registerLanguage('html', xml)
hljs.registerLanguage('xml', xml)
hljs.registerLanguage('css', css)

const md = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: true,
  highlight(code: string, lang: string): string {
    const language = lang && hljs.getLanguage(lang) ? lang : ''
    let highlighted: string
    if (language) {
      try {
        highlighted = hljs.highlight(code, { language, ignoreIllegals: true }).value
      } catch {
        highlighted = md.utils.escapeHtml(code)
      }
    } else {
      highlighted = md.utils.escapeHtml(code)
    }
    const langClass = language ? ` class="language-${language}"` : ''
    // Must start with `<pre`: markdown-it returns the fence output verbatim
    // only when it is already a complete `<pre>` block.
    return (
      `<pre class="code-block hljs"><button type="button" class="code-copy-btn" title="Copy">Copy</button>` +
      `<code${langClass}>${highlighted}</code></pre>\n`
    )
  },
})

export function renderMarkdown(text: string): string {
  return md.render(text)
}

export function handleCodeCopyClick(event: MouseEvent): void {
  const target = event.target as HTMLElement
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
