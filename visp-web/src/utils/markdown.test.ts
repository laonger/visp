// @vitest-environment jsdom
//
// NOTE: this suite runs in jsdom, not the default happy-dom. happy-dom 20.x's
// `Node.prototype.nodeName` getter returns '' (rather than the real node name)
// and its TreeWalker stops descending after a node is removed, both of which
// break DOMPurify (elements get classified as disallowed / later siblings are
// never sanitized). jsdom matches real-browser behavior, so DOMPurify works as
// it does in the Tauri webview.
import { describe, it, expect, vi, beforeAll, beforeEach } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import {
  renderMarkdown,
  handleCodeCopyClick,
  isMarkdownReady,
  markdownReady,
} from './markdown'
import { useChatStore } from '../stores/chat'
import { useFileBrowserStore } from '../stores/fileBrowser'

// Wait for the async md4x init() to finish before exercising the real render
// path; case "not ready" is covered separately with a mocked module.
beforeAll(async () => {
  await markdownReady
})

describe('renderMarkdown 基础渲染', () => {
  it('case1: # Hello 渲染为 h1', () => {
    expect(renderMarkdown('# Hello')).toContain('<h1')
  })

  it('case2: GFM 表格与任务列表', () => {
    const table = renderMarkdown('|a|b|\n|-|-|\n|1|2|\n')
    expect(table).toContain('<table')

    const tasks = renderMarkdown('- [x] done\n- [ ] todo\n')
    expect(tasks).toContain('task-list-item')
    expect(tasks).toContain('checkbox')
  })

  it('case2b: 段落末尾无空行紧跟的表格也被解析', () => {
    // GFM 要求表格前有空行；AI 常在段落末尾直接接表格，预处理应补空行
    const table = renderMarkdown('介绍如下：\n|a|b|\n|-|-|\n|1|2|')
    expect(table).toContain('<table')
    expect(table).toContain('<th>a</th>')
  })
})

describe('renderMarkdown XSS 消毒', () => {

  it('case3: <script> 被 DOMPurify 清除', () => {
    const out = renderMarkdown('<script>alert(1)</script>')
    expect(out).not.toContain('<script')
    expect(out).not.toContain('<SCRIPT')
  })

  it('case4: <img onerror> 事件属性被移除', () => {
    const out = renderMarkdown('<img src=x onerror=alert(1)>')
    expect(out).not.toContain('onerror')
  })

  it('case5: javascript: 链接被清除', () => {
    const out = renderMarkdown('[x](javascript:alert(1))')
    expect(out).not.toContain('javascript:')
  })

  it('case6: 代码块内的 <script> 文本被转义', () => {
    const out = renderMarkdown('```\n<script>alert(1)</script>\n```\n')
    expect(out).not.toContain('<script>')
    expect(out).toContain('&lt;script&gt;')
  })
})

describe('renderMarkdown 代码高亮与链接', () => {
  it('case7: 语言标注生效，输出 hljs 代码块', () => {
    const out = renderMarkdown('```js\nconst x = 1\n```\n')
    expect(out).toContain('class="language-js"')
    expect(out).toContain('hljs')
    expect(out).toContain('code-copy-btn')
  })

  it('case8: 链接添加 target=_blank 与 rel=noopener', () => {
    const out = renderMarkdown('[x](https://example.com)')
    expect(out).toContain('target="_blank"')
    expect(out).toContain('noopener')
    expect(out).toContain('noreferrer')
  })
})

describe('init 未就绪兜底', () => {
  it('case9: init 未完成时不抛异常、返回安全转义文本', async () => {
    vi.resetModules()
    // md4x init 永不 resolve → ready 保持 false
    vi.doMock('md4x/standalone', () => ({
      init: () => new Promise<void>(() => {}),
      renderToHtml: () => '<script>bad</script>',
    }))
    const { renderMarkdown: rm } = await import('./markdown')
    expect(() => rm('# hello')).not.toThrow()
    const out = rm('<script>alert(1)</script>')
    expect(out).not.toContain('<script')
    expect(out).not.toContain('onerror')
    expect(out).toContain('alert(1)')
  })
})

describe('handleCodeCopyClick', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('链接点击拦截并打开新窗口', () => {
    const open = vi.fn()
    vi.stubGlobal('open', open)
    const a = document.createElement('a')
    a.href = 'https://example.com/game'
    const ev = { target: a, preventDefault: vi.fn() } as unknown as MouseEvent
    handleCodeCopyClick(ev)
    expect(ev.preventDefault).toHaveBeenCalled()
    expect(open).toHaveBeenCalledWith('https://example.com/game', '_blank', 'noopener,noreferrer')
    vi.unstubAllGlobals()
  })

  it('点击复制按钮写入剪贴板', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.assign(navigator, { clipboard: { writeText } })
    const btn = document.createElement('button')
    btn.className = 'code-copy-btn'
    btn.textContent = 'Copy'
    const pre = document.createElement('pre')
    const code = document.createElement('code')
    code.textContent = 'let x = 1'
    pre.append(btn, code)
    document.body.append(pre)

    const ev = { target: btn } as unknown as MouseEvent
    handleCodeCopyClick(ev)
    await Promise.resolve()
    expect(writeText).toHaveBeenCalledWith('let x = 1')
    btn.remove()
  })

  it('项目内相对链接点击 → 不 window.open，openPath 被调用', () => {
    const chat = useChatStore()
    chat.projectPath = '/tmp/proj'
    const fileBrowser = useFileBrowserStore()
    const openPath = vi.spyOn(fileBrowser, 'openPath')
    const open = vi.fn()
    vi.stubGlobal('open', open)

    const a = document.createElement('a')
    a.setAttribute('href', 'src/main.js')
    const ev = { target: a, preventDefault: vi.fn() } as unknown as MouseEvent
    handleCodeCopyClick(ev)

    expect(ev.preventDefault).toHaveBeenCalled()
    expect(open).not.toHaveBeenCalled()
    expect(openPath).toHaveBeenCalledWith('src/main.js', 'main.js')
    vi.unstubAllGlobals()
  })

  it('外部 URL（https）点击 → window.open（保持现状）', () => {
    const chat = useChatStore()
    chat.projectPath = '/tmp/proj'
    const open = vi.fn()
    vi.stubGlobal('open', open)

    const a = document.createElement('a')
    a.setAttribute('href', 'https://example.com/game')
    const ev = { target: a, preventDefault: vi.fn() } as unknown as MouseEvent
    handleCodeCopyClick(ev)

    expect(ev.preventDefault).toHaveBeenCalled()
    expect(open).toHaveBeenCalledWith('https://example.com/game', '_blank', 'noopener,noreferrer')
    vi.unstubAllGlobals()
  })

  it('越界路径（../）点击 → 不拦截', () => {
    const chat = useChatStore()
    chat.projectPath = '/tmp/proj'
    const fileBrowser = useFileBrowserStore()
    const openPath = vi.spyOn(fileBrowser, 'openPath')
    const open = vi.fn()
    vi.stubGlobal('open', open)

    const a = document.createElement('a')
    a.setAttribute('href', '../outside.js')
    const ev = { target: a, preventDefault: vi.fn() } as unknown as MouseEvent
    handleCodeCopyClick(ev)

    expect(ev.preventDefault).not.toHaveBeenCalled()
    expect(openPath).not.toHaveBeenCalled()
    expect(open).not.toHaveBeenCalled()
    vi.unstubAllGlobals()
  })

  it('projectPath 为 null 时不拦截', () => {
    // projectPath 默认 null（未选中会话）
    const fileBrowser = useFileBrowserStore()
    const openPath = vi.spyOn(fileBrowser, 'openPath')
    const open = vi.fn()
    vi.stubGlobal('open', open)

    const a = document.createElement('a')
    a.setAttribute('href', 'src/main.js')
    const ev = { target: a, preventDefault: vi.fn() } as unknown as MouseEvent
    handleCodeCopyClick(ev)

    expect(ev.preventDefault).not.toHaveBeenCalled()
    expect(openPath).not.toHaveBeenCalled()
    expect(open).not.toHaveBeenCalled()
    vi.unstubAllGlobals()
  })

  it('代码复制按钮点击 → 复制逻辑不受 pinia 环境影响', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.assign(navigator, { clipboard: { writeText } })
    const btn = document.createElement('button')
    btn.className = 'code-copy-btn'
    btn.textContent = 'Copy'
    const pre = document.createElement('pre')
    const code = document.createElement('code')
    code.textContent = 'let x = 1'
    pre.append(btn, code)
    document.body.append(pre)

    const ev = { target: btn } as unknown as MouseEvent
    handleCodeCopyClick(ev)
    await Promise.resolve()
    expect(writeText).toHaveBeenCalledWith('let x = 1')
    btn.remove()
  })
})

describe('isMarkdownReady', () => {
  it('init 完成后返回 true', () => {
    expect(isMarkdownReady()).toBe(true)
  })
})
