import { describe, it, expect, vi, beforeEach } from 'vitest'
import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { reactive } from 'vue'
import SessionPage from './SessionPage.vue'
import SubagentDrawer from '../components/chat/SubagentDrawer.vue'
import ChatTimeline from '../components/chat/ChatTimeline.vue'
import UserQueryPanel from '../components/chat/UserQueryPanel.vue'
import MessageComposer from '../components/composer/MessageComposer.vue'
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

  it('pendingQuery 非 null → 输入栏上方渲染固定 UserQueryPanel', () => {
    const store = useChatStore()
    store.pendingQuery = {
      queryId: 'q1',
      message: 'Continue?',
      options: ['Yes', 'No'],
      allowOther: false,
    }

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

    const panel = wrapper.findComponent(UserQueryPanel)
    expect(panel.exists()).toBe(true)
    // 固定面板位于输入栏（MessageComposer）上方
    const composer = wrapper.findComponent(MessageComposer)
    expect(composer.exists()).toBe(true)
    const pos = panel.element.compareDocumentPosition(composer.element)
    // Node.DOCUMENT_POSITION_FOLLOWING = 4：panel 在 composer 之前
    expect(pos & 4).toBeTruthy()
  })

  it('pendingQuery 为 null → 不渲染固定 UserQueryPanel', () => {
    const store = useChatStore()
    expect(store.pendingQuery).toBeNull()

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

    expect(wrapper.findComponent(UserQueryPanel).exists()).toBe(false)
  })
})
