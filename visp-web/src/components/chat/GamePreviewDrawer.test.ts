import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { shallowMount, flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from '../../stores/chat'
import PublishGameModal from './PublishGameModal.vue'

const { fetchSessionMock } = vi.hoisted(() => ({
  fetchSessionMock: vi.fn(),
}))

vi.mock('../../api/client', () => ({
  fetchSession: fetchSessionMock,
}))

import GamePreviewDrawer from './GamePreviewDrawer.vue'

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

  it('defaultGameName = project_path 的 basename', async () => {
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
})
