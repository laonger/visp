// @vitest-environment jsdom
//
// jsdom（而非 happy-dom）以便 DOMPurify 在 renderMarkdown 渲染 markdown
// 分支时与真实 Tauri webview 行为一致（同 markdown.test.ts / FilePreviewDrawer.test.ts）。
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'
import { markdownReady } from '../../utils/markdown'
import TodoSidebar from './TodoSidebar.vue'
import type { ProjectFileEntry } from '../../api/types'

// files 端点：/api/sessions/{id}/files[?path=...] 返回 JSON 列表；
// preview 端点：/api/sessions/{id}/preview/{path} 返回 markdown 文本。
const filesUrl = (sessionId: string, path?: string) =>
  path === undefined
    ? `/api/sessions/${sessionId}/files`
    : `/api/sessions/${sessionId}/files?path=${encodeURIComponent(path)}`

const previewUrl = (sessionId: string, path: string) =>
  `/api/sessions/${sessionId}/preview/${encodeURIComponent(path)}`

const entry = (name: string, kind: ProjectFileEntry['kind'] = 'text'): ProjectFileEntry => ({
  name,
  path: name,
  kind,
})

const listResult = (entries: ProjectFileEntry[]) => ({ current: '', parent: '', entries })

// 按 URL 返回不同响应；未注册的 URL 一律视为 404。
function mockFetchByUrl(
  map: Record<string, { ok?: boolean; status?: number; text?: string; json?: unknown }>,
) {
  return vi.fn((url: string) => {
    const entry = map[url]
    if (!entry) {
      return Promise.resolve({
        ok: false,
        status: 404,
        text: async () => '',
        json: async () => null,
      })
    }
    return Promise.resolve({
      ok: entry.ok ?? false,
      status: entry.status ?? (entry.ok ? 200 : 404),
      text: async () => entry.text ?? '',
      json: async () => entry.json,
    })
  })
}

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
      [filesUrl('s1')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.html()).toContain('<h1')
    // 列根目录 1 次 + fetch 内容 1 次
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('根目录无 → 列 docs 找到 docs/todo/TODO.md 并命中', async () => {
    const fetchMock = mockFetchByUrl({
      [filesUrl('s1')]: { ok: true, json: listResult([entry('docs', 'dir')]) },
      [filesUrl('s1', 'docs')]: { ok: true, json: listResult([entry('todo', 'dir')]) },
      [filesUrl('s1', 'docs/todo')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'docs/todo/TODO.md')]: { ok: true, text: '# Docs Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.html()).toContain('<h1')
    // 列根/docs/docs/todo + fetch 内容 = 4 次；全部是存在的路径，无 404
    expect(fetchMock).toHaveBeenCalledTimes(4)
  })

  it('不存在 TODO.md → 不渲染任何内容，且只请求列目录（无 404 preview）', async () => {
    const fetchMock = mockFetchByUrl({
      [filesUrl('s1')]: { ok: true, json: listResult([entry('js', 'dir'), entry('index.html')]) },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    // 无任何可见内容（无 header/提示/占位）
    expect(wrapper.text()).toBe('')
    // 只请求列根目录，没有对不存在路径发 404 请求
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const [calledUrl] = fetchMock.mock.calls[0]
    expect(calledUrl).toBe(filesUrl('s1'))
  })

  it('非 404 错误（HTTP 500）→ 显示错误提示', async () => {
    const fetchMock = mockFetchByUrl({
      [filesUrl('s1')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'TODO.md')]: { ok: false, status: 500, text: '' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.text()).toContain('HTTP 500')
  })

  it('会话切换 → 重新加载新会话的 TODO', async () => {
    const fetchMock = mockFetchByUrl({
      [filesUrl('s1')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Session One' },
      [filesUrl('s2')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s2', 'TODO.md')]: { ok: true, text: '# Session Two' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    expect(wrapper.html()).toContain('Session One')

    await wrapper.setProps({ sessionId: 's2' })
    await flushPromises()

    expect(wrapper.html()).toContain('Session Two')
    expect(fetchMock).toHaveBeenCalledTimes(4)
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
      [filesUrl('s1')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()
    expect(fetchMock).toHaveBeenCalledTimes(2)

    vi.useFakeTimers()
    FakeWebSocket.instances[0].emit({ type: 'file_changed', path: 'TODO.md' })
    await vi.advanceTimersByTimeAsync(300)

    expect(fetchMock).toHaveBeenCalledTimes(4)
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
      [filesUrl('s1')]: { ok: true, json: listResult([entry('TODO.md')]) },
      [previewUrl('s1', 'TODO.md')]: { ok: true, text: '# Hello Todo' },
    })
    vi.stubGlobal('fetch', fetchMock)

    const wrapper = shallowMount(TodoSidebar, { props: { sessionId: 's1' } })
    await flushPromises()

    expect(wrapper.find('.todo-markdown').exists()).toBe(true)
  })
})
