// @vitest-environment jsdom
//
// jsdom（而非 happy-dom）以便 DOMPurify 在 renderMarkdown 渲染 markdown
// 分支时与真实 Tauri webview 行为一致（同 markdown.test.ts / FilePreviewDrawer.test.ts）。
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'
import { markdownReady } from '../../utils/markdown'
import TodoSidebar from './TodoSidebar.vue'

// 按 URL 返回不同响应；未注册的 URL 一律视为 404。
function mockFetchByUrl(map: Record<string, { ok?: boolean; status?: number; text?: string }>) {
  return vi.fn((url: string) => {
    const entry = map[url]
    if (!entry) {
      return Promise.resolve({ ok: false, status: 404, text: async () => '' })
    }
    return Promise.resolve({
      ok: entry.ok ?? false,
      status: entry.status ?? (entry.ok ? 200 : 404),
      text: async () => entry.text ?? '',
    })
  })
}

const previewUrl = (sessionId: string, path: string) =>
  `/api/sessions/${sessionId}/preview/${encodeURIComponent(path)}`

// 记录 WebSocket 连接并支持手动触发 onmessage，用于验证 watch 连接逻辑。
class FakeWebSocket {
  static instances: FakeWebSocket[] = []
  url: string
  onmessage: ((ev: { data: string }) => void) | null = null
  close = vi.fn()

  constructor(url: string) {
    this.url = url
    FakeWebSocket.instances.push(this)
  }

  emit(data: unknown) {
    this.onmessage?.({ data: JSON.stringify(data) })
  }
}

describe('TodoSidebar', () => {
  beforeAll(async () => {
    await markdownReady
  })

  beforeEach(() => {
    vi.stubGlobal('fetch', mockFetchByUrl({}))
    vi.stubGlobal('WebSocket', FakeWebSocket)
    FakeWebSocket.instances = []
  })

  afterEach(() => {
    vi.unstubAllGlobals()
    vi.useRealTimers()
  })

  it('sessionId 为 null → 显示"请先选择一个会话"空态', () => {
    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: null } })

    expect(wrapper.text()).toContain('请先选择一个会话')
  })

  it('根目录 TODO.md 命中 → 渲染 markdown（含 <h1>）', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.html()).toContain('<h1')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('根目录 404 → 尝试 docs/todo/TODO.md 并命中', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: false, status: 404 },
      [previewUrl('s1', 'docs/todo/TODO.md')]: { ok: true, text: '# Docs Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.html()).toContain('<h1')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('全部路径 404 → 显示"项目内未找到 TODO.md"提示', async () => {
    const fetchMock = mockFetchByUrl({})
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.text()).toContain('项目内未找到 TODO.md')
    // 依次尝试 TODO.md / docs/todo/TODO.md / docs/TODO.md 三个路径
    expect(fetchMock).toHaveBeenCalledTimes(3)
  })

  it('非 404 错误（HTTP 500）→ 显示错误提示', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: false, status: 500 },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.text()).toContain('HTTP 500')
  })

  it('会话切换 → 重新加载新会话的 TODO', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Session One' },
      [previewUrl('s2', 'TODO.md')]: { ok: true, text: '# Session Two' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    expect(wrapper.html()).toContain('Session One')

    await wrapper.setProps({ sessionId: 's2' })
    await flushPromises()

    expect(wrapper.html()).toContain('Session Two')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  // —— watch WebSocket 实时刷新 ——

  const watchUrl = (sessionId: string) => `/api/sessions/${sessionId}/preview/watch`

  it('sessionId 存在 → 连接 watch WebSocket（URL 正确）', async () => {
    shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(FakeWebSocket.instances).toHaveLength(1)
    expect(FakeWebSocket.instances[0].url).toBe(watchUrl('s1'))
  })

  it('收到 file_changed 消息 → 重新加载 TODO', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    expect(fetchMock).toHaveBeenCalledTimes(1)

    vi.useFakeTimers()
    FakeWebSocket.instances[0].emit({ type: 'file_changed', path: 'TODO.md' })
    await vi.advanceTimersByTimeAsync(300)

    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(wrapper.html()).toContain('<h1')
  })

  it('sessionId 变化 → 关闭旧 watch 连接并重新连接', async () => {
    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    expect(FakeWebSocket.instances).toHaveLength(1)
    const first = FakeWebSocket.instances[0]

    await wrapper.setProps({ sessionId: 's2' })
    await flushPromises()

    expect(first.close).toHaveBeenCalledTimes(1)
    expect(FakeWebSocket.instances).toHaveLength(2)
    expect(FakeWebSocket.instances[1].url).toBe(watchUrl('s2'))
  })

  it('组件卸载 → 关闭 watch WebSocket', async () => {
    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    const ws = FakeWebSocket.instances[0]

    wrapper.unmount()

    expect(ws.close).toHaveBeenCalledTimes(1)
  })

  it('内容渲染包含 .todo-markdown class', async () => {
    const fetchMock = mockFetchByUrl({
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.find('.todo-markdown').exists()).toBe(true)
  })
})
