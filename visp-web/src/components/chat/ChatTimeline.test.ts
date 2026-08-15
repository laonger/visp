import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useChatStore, type Message } from '../../stores/chat'
import ChatTimeline from './ChatTimeline.vue'
import ToolCallBlock from './ToolCallBlock.vue'
import AgentCallCard from './AgentCallCard.vue'
import UserQueryPanel from './UserQueryPanel.vue'

// ChatTimeline uses @tanstack/vue-virtual for windowed rendering; in the test
// env the scroll container has no measurable size, so the virtualizer would
// render zero rows. Stub it to render every message as a row.
const { mockScrollToIndex } = vi.hoisted(() => ({
  mockScrollToIndex: vi.fn(),
}))

vi.mock('@tanstack/vue-virtual', () => {
  return {
    useVirtualizer: (optionsRef: { value: { count: number } }) => {
      const virtualizer = {
        getVirtualItems: () =>
          Array.from({ length: optionsRef.value.count }, (_, index) => ({
            index,
            key: index,
            start: index * 90,
          })),
        getTotalSize: () => optionsRef.value.count * 90,
        measureElement: () => {},
        scrollToIndex: mockScrollToIndex,
      }
      Object.defineProperty(virtualizer, 'value', {
        get: () => virtualizer,
      })
      return virtualizer
    },
  }
})

let nextMessageId = 1

function makeToolCall(callId: string): Message {
  return {
    id: nextMessageId++,
    type: 'tool_call',
    content: '{"prompt":"do the thing"}',
    callId,
    toolName: 'run_subagent',
    timestamp: Date.now(),
  }
}

function mountTimeline(messages: Message[], bindings: Record<string, string> = {}) {
  const store = useChatStore()
  store.messages.push(...messages)
  for (const [callId, subSessionId] of Object.entries(bindings)) {
    store.agentCallBindings.set(callId, subSessionId)
  }
  // Ensure the bound subagent exists so the card can render (needed when
  // components render for real instead of as stubs).
  store.subagents.set('sub-1', {
    agentName: 'explorer',
    status: 'running',
    messages: [],
    streamingText: '',
    usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
    associatedCallId: 'call-1',
    taskPrompt: 'do the thing',
    result: null,
    isError: false,
  })
  const wrapper = shallowMount(ChatTimeline)
  return { store, wrapper }
}

describe('ChatTimeline', () => {
  beforeEach(() => {
    nextMessageId = 1
    setActivePinia(createPinia())
    mockScrollToIndex.mockClear()
    // scrollToBottom 的重试依赖 rAF；同步执行避免测试结束时的 pending timer
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
      cb(0)
      return 1
    })
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('tool_call 未绑定时渲染 ToolCallBlock', () => {
    const { wrapper } = mountTimeline([makeToolCall('call-1')])

    const block = wrapper.findComponent(ToolCallBlock)
    expect(block.exists()).toBe(true)
    expect(block.props('msg')).toMatchObject({ type: 'tool_call', callId: 'call-1' })
    expect(wrapper.findComponent(AgentCallCard).exists()).toBe(false)
  })

  it('tool_call 已绑定时渲染 AgentCallCard 并传入 subSessionId', () => {
    const { wrapper } = mountTimeline([makeToolCall('call-1')], { 'call-1': 'sub-1' })

    const card = wrapper.findComponent(AgentCallCard)
    expect(card.exists()).toBe(true)
    expect(card.props('subSessionId')).toBe('sub-1')
    expect(wrapper.findComponent(ToolCallBlock).exists()).toBe(false)
  })

  it('绑定后从 ToolCallBlock 原地切换为 AgentCallCard', async () => {
    const { store, wrapper } = mountTimeline([makeToolCall('call-1')])
    expect(wrapper.findComponent(ToolCallBlock).exists()).toBe(true)
    expect(wrapper.findComponent(AgentCallCard).exists()).toBe(false)

    store.agentCallBindings.set('call-1', 'sub-1')
    await nextTick()

    expect(wrapper.findComponent(ToolCallBlock).exists()).toBe(false)
    const card = wrapper.findComponent(AgentCallCard)
    expect(card.exists()).toBe(true)
    expect(card.props('subSessionId')).toBe('sub-1')
  })

  it('messages 含 user_query 时渲染 UserQueryPanel', () => {
    const userQueryMsg: Message = {
      id: nextMessageId++,
      type: 'user_query',
      content: 'Continue?',
      queryId: 'q1',
      options: ['Yes', 'No'],
      allowOther: true,
      answered: false,
      timestamp: Date.now(),
    }
    const { wrapper } = mountTimeline([userQueryMsg])

    const panel = wrapper.findComponent(UserQueryPanel)
    expect(panel.exists()).toBe(true)
    expect(panel.props('msg')).toMatchObject({ type: 'user_query', queryId: 'q1' })
  })

  it('挂载时已有消息则用 scrollToIndex 滚动到底', () => {
    mountTimeline([makeToolCall('call-1')])

    expect(mockScrollToIndex).toHaveBeenCalledWith(0, { align: 'end' })
  })

  it('消息批量填充（恢复会话）后用 scrollToIndex 滚动到底', async () => {
    const { store } = mountTimeline([])
    store.messages.push(
      ...Array.from({ length: 63 }, (_, i) => makeToolCall(`c${i}`)),
    )
    await flushPromises()

    expect(mockScrollToIndex).toHaveBeenCalledWith(62, { align: 'end' })
  })
})
