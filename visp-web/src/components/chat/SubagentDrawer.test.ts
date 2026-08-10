import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from '../../stores/chat'
import type { Message } from '../../stores/chat'
import type { SubagentState } from '../../api/types'
import SubagentDrawer from './SubagentDrawer.vue'
import ThinkingBlock from './ThinkingBlock.vue'
import ToolCallBlock from './ToolCallBlock.vue'
import AssistantMessage from './AssistantMessage.vue'
import StreamingText from './StreamingText.vue'

describe('SubagentDrawer', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('activeSubagentId 为 null 时不渲染抽屉', () => {
    const store = useChatStore()
    expect(store.activeSubagentId).toBeNull()

    const wrapper = shallowMount(SubagentDrawer)

    expect(wrapper.find('.subagent-drawer').exists()).toBe(false)
  })

  it('有值时渲染抽屉并显示 agent 名（fuchsia）与状态符号', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ agentName: 'coder', status: 'running' }))

    const wrapper = shallowMount(SubagentDrawer)

    expect(wrapper.find('.subagent-drawer').exists()).toBe(true)
    expect(wrapper.text()).toContain('coder')
    const status = wrapper.find('.subagent-status')
    expect(status.text()).toContain('▶')
    expect(status.classes().join(' ')).toMatch(/yellow/)
  })

  it('done 状态显示 ✓ 符号与绿色样式', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ status: 'done' }))

    const wrapper = shallowMount(SubagentDrawer)

    const status = wrapper.find('.subagent-status')
    expect(status.text()).toContain('✓')
    expect(status.classes().join(' ')).toMatch(/green/)
  })

  it('error 状态显示 ✗ 符号与红色样式', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ status: 'error' }))

    const wrapper = shallowMount(SubagentDrawer)

    const status = wrapper.find('.subagent-status')
    expect(status.text()).toContain('✗')
    expect(status.classes().join(' ')).toMatch(/red/)
  })

  it('渲染 task prompt（📋 前缀，cyan 色）', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ taskPrompt: 'Fix the bug in module X' }))

    const wrapper = shallowMount(SubagentDrawer)

    const prompt = wrapper.find('.subagent-task-prompt')
    expect(prompt.exists()).toBe(true)
    expect(prompt.text()).toContain('📋')
    expect(prompt.text()).toContain('Fix the bug in module X')
    expect(prompt.find('pre').classes().join(' ')).toMatch(/cyan/)
  })

  it('task prompt 为空时不渲染', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ taskPrompt: '' }))

    const wrapper = shallowMount(SubagentDrawer)

    expect(wrapper.find('.subagent-task-prompt').exists()).toBe(false)
  })

  it('渲染子 agent 的 messages 流（复用现有组件）', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set(
      'sub-1',
      makeSubagent({
        messages: [
          makeMessage('thinking', 'deep thought'),
          makeMessage('tool_call', '{}', { toolName: 'coder_tool' }),
          makeMessage('assistant', 'final answer'),
        ],
      }),
    )

    const wrapper = shallowMount(SubagentDrawer)

    const thinking = wrapper.findComponent(ThinkingBlock)
    expect(thinking.exists()).toBe(true)
    expect(thinking.props('msg')).toMatchObject({ type: 'thinking', content: 'deep thought' })

    const tool = wrapper.findComponent(ToolCallBlock)
    expect(tool.exists()).toBe(true)
    expect(tool.props('msg')).toMatchObject({ type: 'tool_call', toolName: 'coder_tool' })

    const assistant = wrapper.findComponent(AssistantMessage)
    expect(assistant.exists()).toBe(true)
    expect(assistant.props('msg')).toMatchObject({ type: 'assistant', content: 'final answer' })
  })

  it('显示子 agent 的 streamingText', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ streamingText: 'streaming now' }))

    const wrapper = shallowMount(SubagentDrawer)

    expect(wrapper.find('.subagent-streaming').exists()).toBe(true)
    const streaming = wrapper.findComponent(StreamingText)
    expect(streaming.exists()).toBe(true)
    expect(streaming.props('text')).toBe('streaming now')
  })

  it('显示子 agent 的 usage（inputTokens/outputTokens）', () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent({ usage: { inputTokens: 12, outputTokens: 34, toolCalls: 2 } }))

    const wrapper = shallowMount(SubagentDrawer)

    expect(wrapper.find('.subagent-usage').exists()).toBe(true)
    expect(wrapper.text()).toContain('12')
    expect(wrapper.text()).toContain('34')
  })

  it('点击关闭按钮调用 setActiveSubagent(null)', async () => {
    const store = useChatStore()
    store.setActiveSubagent('sub-1')
    store.subagents.set('sub-1', makeSubagent())

    const wrapper = shallowMount(SubagentDrawer)

    await wrapper.find('.subagent-close').trigger('click')

    expect(store.activeSubagentId).toBeNull()
  })
})

let nextMessageId = 1

function makeMessage(type: Message['type'], content: string, overrides: Partial<Message> = {}): Message {
  return {
    id: nextMessageId++,
    type,
    content,
    timestamp: Date.now(),
    ...overrides,
  }
}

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
