import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { shallowMount, flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from '../../stores/chat'
import PublishGameModal from './PublishGameModal.vue'

const { fetchSessionMock, fetchProjectFilesMock, captureFrameMock } = vi.hoisted(() => ({
  fetchSessionMock: vi.fn(),
  fetchProjectFilesMock: vi.fn(),
  captureFrameMock: vi.fn(),
}))

vi.mock('../../api/client', () => ({
  fetchSession: fetchSessionMock,
  fetchProjectFiles: fetchProjectFilesMock,
}))

vi.mock('../../utils/captureFrame', () => ({
  captureFrame: captureFrameMock,
}))

import GamePreviewDrawer from './GamePreviewDrawer.vue'
import { buildPreviewUrl } from '../../utils/previewUrl'

function makeSession(projectPath: string) {
  return {
    session_id: 's1',
    status: 'active',
    project_path: projectPath,
    model_key: 'k',
    model: 'm',
    last_user_message: '',
    available_models: [],
    model_keys: [],
  }
}

const emptyFiles = { current: '', parent: '', entries: [] }

function openDrawer() {
  const store = useChatStore()
  store.currentSessionId = 's1'
  store.gamePreviewOpen = true
  return store
}

describe('GamePreviewDrawer', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    fetchSessionMock.mockReset()
    fetchProjectFilesMock.mockReset()
    captureFrameMock.mockReset()
    // 默认：design/TODO 均无内容 → inferGameName 落到 basename
    fetchProjectFilesMock.mockResolvedValue(emptyFiles)
    captureFrameMock.mockResolvedValue({ error: 'timeout' })
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('抽屉打开时渲染发布按钮', () => {
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    const btn = wrapper.find('.publish-btn')
    expect(btn.exists()).toBe(true)
    expect(btn.text()).toContain('发布')
  })

  it('点击发布按钮：调用 fetchSession 并打开发布弹窗', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(fetchSessionMock).toHaveBeenCalledWith('s1')
    const modal = wrapper.findComponent(PublishGameModal)
    expect(modal.exists()).toBe(true)
    expect(modal.props('sessionId')).toBe('s1')
  })

  it('defaultGameName = AI 推断名（有 design 文件用文件名 topic）', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    // 新 inferGameName 先列根目录（含 docs），再列 docs/design
    fetchProjectFilesMock
      .mockResolvedValueOnce({
        current: '',
        parent: '',
        entries: [{ name: 'docs', path: 'docs', kind: 'dir' }],
      })
      .mockResolvedValueOnce({
        current: 'docs/design',
        parent: '',
        entries: [
          {
            name: '2026-08-15-pong-design.md',
            path: 'docs/design/2026-08-15-pong-design.md',
            kind: 'text',
          },
        ],
      })
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.findComponent(PublishGameModal).props('defaultName')).toBe('pong')
  })

  it('defaultGameName = AI 推断名（无 design → TODO.md 标题）', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    fetchProjectFilesMock
      .mockResolvedValueOnce({
        current: '',
        parent: '',
        entries: [{ name: 'TODO.md', path: 'TODO.md', kind: 'text' }],
      })
      .mockResolvedValueOnce({
        current: 'TODO.md',
        parent: '',
        entries: [],
        content: '# Pong 游戏\n\n',
      })
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.findComponent(PublishGameModal).props('defaultName')).toBe('Pong 游戏')
  })

  it('defaultGameName 回退 project_path basename（无 design/TODO/user 消息）', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.findComponent(PublishGameModal).props('defaultName')).toBe('my-game')
  })

  it('fetchSession 失败：弹窗仍打开，defaultName 回退为空字符串', async () => {
    fetchSessionMock.mockRejectedValue(new Error('boom'))
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    const modal = wrapper.findComponent(PublishGameModal)
    expect(modal.exists()).toBe(true)
    expect(modal.props('defaultName')).toBe('')
  })

  it('openPublish 触发 iframe 截图，成功后将 dataUrl 传给弹窗', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    captureFrameMock.mockResolvedValue({ dataUrl: 'data:image/png;base64,AAA' })
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()
    await flushPromises()

    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    const modal = wrapper.findComponent(PublishGameModal)
    expect(modal.props('coverDataUrl')).toBe('data:image/png;base64,AAA')
  })

  it('截图失败（error/timeout）：coverDataUrl 为空，不阻塞弹窗打开', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    captureFrameMock.mockResolvedValue({ error: 'timeout' })
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()
    await flushPromises()

    expect(wrapper.findComponent(PublishGameModal).exists()).toBe(true)
    expect(wrapper.findComponent(PublishGameModal).props('coverDataUrl')).toBe('')
  })

  it('弹窗 close 事件：关闭后弹窗卸载', async () => {
    fetchSessionMock.mockResolvedValue(makeSession('/Users/me/games/my-game'))
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()
    expect(wrapper.findComponent(PublishGameModal).exists()).toBe(true)

    wrapper.findComponent(PublishGameModal).vm.$emit('close')
    await nextTick()

    expect(wrapper.findComponent(PublishGameModal).exists()).toBe(false)
  })

  it('抽屉未打开：不渲染发布按钮', () => {
    const wrapper = shallowMount(GamePreviewDrawer)

    expect(wrapper.find('.publish-btn').exists()).toBe(false)
  })

  // —— iframe 焦点（WKWebView 下键盘事件依赖显式 focus）——

  function stubIframeFocus() {
    const contentWindow = { focus: vi.fn() }
    const getterSpy = vi
      .spyOn(window.HTMLIFrameElement.prototype, 'contentWindow', 'get')
      .mockReturnValue(contentWindow as unknown as Window)
    return { contentWindow, getterSpy }
  }

  it('iframe 加载完成后调用 contentWindow.focus()', async () => {
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)
    const { contentWindow } = stubIframeFocus()

    await wrapper.find('iframe').trigger('load')

    expect(contentWindow.focus).toHaveBeenCalledTimes(1)
  })

  it('抽屉打开后 iframe 获得焦点', async () => {
    const store = useChatStore()
    store.currentSessionId = 's1'
    const { contentWindow } = stubIframeFocus()
    // 打开会触发 watch → connectWatcher，stub WebSocket 避免 happy-dom URL 校验报错
    class FakeWS {
      close = vi.fn()
    }
    vi.stubGlobal('WebSocket', FakeWS)

    shallowMount(GamePreviewDrawer)
    store.gamePreviewOpen = true
    await nextTick()
    await nextTick()

    expect(contentWindow.focus).toHaveBeenCalledTimes(1)
  })

  it('reload 后新 iframe 加载完成时再次聚焦', async () => {
    openDrawer()
    const wrapper = shallowMount(GamePreviewDrawer)
    const { contentWindow } = stubIframeFocus()

    await wrapper.find('iframe').trigger('load')
    expect(contentWindow.focus).toHaveBeenCalledTimes(1)

    await wrapper.find('.reload-btn').trigger('click')
    const newIframe = wrapper.find('iframe')
    await newIframe.trigger('load')

    expect(contentWindow.focus).toHaveBeenCalledTimes(2)
  })

  // —— previewUrl 逐路径段编码 ——

  describe('buildPreviewUrl', () => {
    const base = '/api'
    const sessionId = 's1'

    it('单段文件：斜杠保留，仅编码段内特殊字符', () => {
      expect(buildPreviewUrl(base, sessionId, 'index.html', 0)).toBe(
        '/api/sessions/s1/preview/index.html?_=0',
      )
    })

    it('多级路径：斜杠作为路径分隔符保留，不被编码', () => {
      expect(buildPreviewUrl(base, sessionId, 'test/test.html', 0)).toBe(
        '/api/sessions/s1/preview/test/test.html?_=0',
      )
      expect(buildPreviewUrl(base, sessionId, 'a/b/c.html', 0)).toBe(
        '/api/sessions/s1/preview/a/b/c.html?_=0',
      )
    })

    it('段内特殊字符被编码（空格、中文等）', () => {
      expect(buildPreviewUrl(base, sessionId, 'my file.html', 0)).toBe(
        '/api/sessions/s1/preview/my%20file.html?_=0',
      )
      expect(buildPreviewUrl(base, sessionId, '游戏/index.html', 0)).toBe(
        '/api/sessions/s1/preview/%E6%B8%B8%E6%88%8F/index.html?_=0',
      )
    })

    it('空字符串：不产生多余斜杠', () => {
      expect(buildPreviewUrl(base, sessionId, '', 0)).toBe(
        '/api/sessions/s1/preview/?_=0',
      )
    })
  })
})
