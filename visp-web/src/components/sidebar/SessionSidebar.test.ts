import { describe, it, expect, vi, beforeEach } from 'vitest'
import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { ref } from 'vue'
import SessionSidebar from './SessionSidebar.vue'
import { useChatStore } from '../../stores/chat'
import type { SessionDto } from '../../api/types'

const refetchMock = vi.hoisted(() => vi.fn())
const sessionsMock = vi.hoisted(() => ({ value: [] as SessionDto[] }))
const menuItemNewMock = vi.hoisted(() => vi.fn())
const menuNewMock = vi.hoisted(() => vi.fn())
const popupMock = vi.hoisted(() => vi.fn())

vi.mock('vue-router', () => ({
  useRoute: vi.fn(() => ({ params: {} })),
  useRouter: vi.fn(() => ({ push: vi.fn() })),
}))

vi.mock('@tauri-apps/api/menu', () => ({
  MenuItem: { new: menuItemNewMock },
  Menu: { new: menuNewMock },
}))

vi.mock('../../composables/useSessions', () => ({
  useSessions: vi.fn(() => ({
    sessions: ref(sessionsMock.value),
    isLoading: ref(false),
    createSession: { mutate: vi.fn(), isPending: ref(false) },
    refetch: refetchMock,
  })),
}))

vi.mock('../../composables/useDaemon', () => ({
  useDaemonHealth: vi.fn(() => ({ isAlive: ref(true), version: ref('test') })),
}))

describe('SessionSidebar', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    refetchMock.mockReset()
    sessionsMock.value = []
    menuItemNewMock.mockReset()
    menuNewMock.mockReset()
    popupMock.mockReset()
  })

  it('refetches session list when a new user message is sent', async () => {
    const store = useChatStore()
    const wrapper = shallowMount(SessionSidebar)

    expect(refetchMock).not.toHaveBeenCalled()

    // Simulate sending the first message: the store appends a user message
    // and the sidebar should refresh the session list so the title updates
    // from "New session" to the user's request.
    store.appendUserMessage('请制作一个打砖块游戏')
    await new Promise((r) => setTimeout(r, 10))

    expect(refetchMock).toHaveBeenCalled()
    wrapper.unmount()
  })

  it('refetches only once for multiple messages in the same tick', async () => {
    const store = useChatStore()
    const wrapper = shallowMount(SessionSidebar)

    store.appendUserMessage('message one')
    store.appendUserMessage('message two')
    await new Promise((r) => setTimeout(r, 10))

    expect(refetchMock).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('opens a native context menu on right-click and copies the session id', async () => {
    const session: SessionDto = {
      session_id: 'sess-123',
      status: 'idle',
      project_path: '/tmp/proj',
      model_key: 'gpt-4o',
      model: 'gpt-4o',
      last_user_message: 'hello',
      available_models: ['gpt-4o'],
      model_keys: ['gpt-4o'],
    }
    sessionsMock.value = [session]

    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    })

    menuItemNewMock.mockResolvedValue({ id: 'copy-session-id' })
    menuNewMock.mockResolvedValue({ popup: popupMock })
    popupMock.mockResolvedValue(undefined)

    const wrapper = shallowMount(SessionSidebar)
    const li = wrapper.find('li')
    expect(li.exists()).toBe(true)

    await li.trigger('contextmenu', { clientX: 100, clientY: 200 })
    await new Promise((r) => setTimeout(r, 0))

    // A fresh menu item is created for the right-clicked session.
    expect(menuItemNewMock).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'copy-session-id', text: '复制会话 id' }),
    )
    expect(menuNewMock).toHaveBeenCalledWith(
      expect.objectContaining({ items: expect.any(Array) }),
    )
    expect(popupMock).toHaveBeenCalled()

    // Invoking the menu item's action copies the right-clicked session's id.
    const options = menuItemNewMock.mock.calls[0][0]
    options.action()
    await new Promise((r) => setTimeout(r, 0))
    expect(writeText).toHaveBeenCalledWith('sess-123')

    wrapper.unmount()
  })

  it('does not open a native menu outside Tauri', async () => {
    const session: SessionDto = {
      session_id: 'sess-456',
      status: 'idle',
      project_path: '/tmp/proj',
      model_key: 'gpt-4o',
      model: 'gpt-4o',
      last_user_message: 'hello',
      available_models: ['gpt-4o'],
      model_keys: ['gpt-4o'],
    }
    sessionsMock.value = [session]

    vi.stubGlobal('__TAURI_INTERNALS__', undefined)
    try {
      const wrapper = shallowMount(SessionSidebar)
      const li = wrapper.find('li')
      expect(li.exists()).toBe(true)

      await li.trigger('contextmenu', { clientX: 100, clientY: 200 })
      await new Promise((r) => setTimeout(r, 0))

      expect(menuItemNewMock).not.toHaveBeenCalled()
      expect(popupMock).not.toHaveBeenCalled()

      wrapper.unmount()
    } finally {
      vi.stubGlobal('__TAURI_INTERNALS__', { invoke: vi.fn() })
    }
  })
})
