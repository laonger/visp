import { describe, it, expect, vi, beforeEach } from 'vitest'
import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { ref } from 'vue'
import SessionSidebar from './SessionSidebar.vue'
import { useChatStore } from '../../stores/chat'

const refetchMock = vi.hoisted(() => vi.fn())

vi.mock('vue-router', () => ({
  useRoute: vi.fn(() => ({ params: {} })),
  useRouter: vi.fn(() => ({ push: vi.fn() })),
}))

vi.mock('../../composables/useSessions', () => ({
  useSessions: vi.fn(() => ({
    sessions: ref([]),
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
})
