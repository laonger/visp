import { describe, it, expect, vi, beforeEach } from 'vitest'
import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { reactive } from 'vue'
import SessionPage from './SessionPage.vue'
import SubagentDrawer from '../components/chat/SubagentDrawer.vue'
import ChatTimeline from '../components/chat/ChatTimeline.vue'
import { useChatStore } from '../stores/chat'
import type { SubagentState } from '../api/types'

vi.mock('vue-router', () => ({
  useRoute: vi.fn(() => reactive({ params: { id: 'session-1' } })),
}))

vi.mock('../composables/useChat', () => ({
  useChat: vi.fn(() => ({
    ensureSession: vi.fn(),
    disconnectWs: vi.fn(),
  })),
}))

function makeSubagent(overrides: Partial<SubagentState> = {}): SubagentState {
  return {
    agentName: 'coder',
    status: 'running',
    messages: [],
    streamingText: '',
    usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
    associatedCallId: null,
    taskPrompt: '',
    result: null,
    isError: false,
    ...overrides,
  }
}

describe('SessionPage', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('activeSubagentId 为 null 时不渲染抽屉', () => {
    const store = useChatStore()
    expect(store.activeSubagentId).toBeNull()

    const wrapper = shallowMount(SessionPage, {
      global: {
        stubs: {
          AppLayout: false,
          SessionSidebar: true,
          SubagentDrawer: false,
          ThinkingBlock: true,
          ToolCallBlock: true,
          AssistantMessage: true,
          StreamingText: true,
        },
      },
    })

    expect(wrapper.findComponent(SubagentDrawer).exists()).toBe(true)
    expect(wrapper.find('.subagent-drawer').exists()).toBe(false)
  })

  it('activeSubagentId 有值时渲染抽屉', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ agentName: 'coder', status: 'running' }))

    const wrapper = shallowMount(SessionPage, {
      global: {
        stubs: {
          AppLayout: false,
          SessionSidebar: true,
          SubagentDrawer: false,
          ThinkingBlock: true,
          ToolCallBlock: true,
          AssistantMessage: true,
          StreamingText: true,
        },
      },
    })

    expect(wrapper.findComponent(SubagentDrawer).exists()).toBe(true)
    expect(wrapper.find('.subagent-drawer').exists()).toBe(true)
    expect(wrapper.text()).toContain('coder')
  })

  it('抽屉接入不影响主对话布局', () => {
    const wrapper = shallowMount(SessionPage, {
      global: {
        stubs: {
          AppLayout: false,
          SessionSidebar: true,
          SubagentDrawer: false,
          ThinkingBlock: true,
          ToolCallBlock: true,
          AssistantMessage: true,
          StreamingText: true,
        },
      },
    })

    expect(wrapper.findComponent(ChatTimeline).exists()).toBe(true)
  })
})
