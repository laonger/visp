import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from '../../stores/chat'
import type { SubagentState, SubagentStatus } from '../../api/types'
import AgentCallCard from './AgentCallCard.vue'

function makeSub(status: SubagentStatus, taskPrompt: string, result: string | null): SubagentState {
  return {
    agentName: 'explorer',
    status,
    messages: [],
    streamingText: '',
    usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
    associatedCallId: null,
    taskPrompt,
    result,
    isError: status === 'error',
  }
}

function mountCard(
  subSessionId = 'sub-1',
  status: SubagentStatus = 'running',
  taskPrompt = 'do the thing',
  result: string | null = null,
) {
  const store = useChatStore()
  store.subagents.set(subSessionId, makeSub(status, taskPrompt, result))
  const wrapper = mount(AgentCallCard, { props: { subSessionId } })
  return { store, wrapper }
}

describe('AgentCallCard', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('渲染 agent 名（fuchsia 色）', () => {
    const { wrapper } = mountCard('sub-1', 'running', 'do the thing')
    expect(wrapper.text()).toContain('explorer')
    const name = wrapper.find('.text-fuchsia-400')
    expect(name.exists()).toBe(true)
  })

  it('渲染 short session ID（前 8 字符）', () => {
    const { wrapper } = mountCard('abc123def456', 'running', 'do the thing')
    expect(wrapper.text()).toContain('abc123de')
  })

  it('running 状态显示 ▶ 符号与黄色样式', () => {
    const { wrapper } = mountCard('sub-1', 'running', 'do the thing')
    expect(wrapper.text()).toContain('▶')
    const icon = wrapper.find('[data-status-icon]')
    expect(icon.exists()).toBe(true)
    expect(icon.classes().join(' ')).toMatch(/yellow/)
  })

  it('done 状态显示 ✓ 符号与绿色样式', () => {
    const { wrapper } = mountCard('sub-1', 'done', 'do the thing', 'all good')
    expect(wrapper.text()).toContain('✓')
    const icon = wrapper.find('[data-status-icon]')
    expect(icon.exists()).toBe(true)
    expect(icon.classes().join(' ')).toMatch(/green/)
  })

  it('error 状态显示 ✗ 符号与红色样式', () => {
    const { wrapper } = mountCard('sub-1', 'error', 'do the thing', 'boom')
    expect(wrapper.text()).toContain('✗')
    const icon = wrapper.find('[data-status-icon]')
    expect(icon.exists()).toBe(true)
    expect(icon.classes().join(' ')).toMatch(/red/)
  })

  it('折叠态显示 taskPrompt 首行摘要（gray-500）', () => {
    const { wrapper } = mountCard('sub-1', 'running', 'first line\nsecond line\nthird line')
    expect(wrapper.text()).toContain('first line')
    expect(wrapper.text()).not.toContain('second line')
    expect(wrapper.text()).not.toContain('third line')
  })

  it('折叠态 done 显示 ✓ result 首行摘要', () => {
    const { wrapper } = mountCard('sub-1', 'done', 'prompt text', 'result first\nresult second')
    expect(wrapper.text()).toContain('✓')
    expect(wrapper.text()).toContain('result first')
    expect(wrapper.text()).not.toContain('result second')
  })

  it('折叠态 error 显示 ✗ result 首行摘要', () => {
    const { wrapper } = mountCard('sub-1', 'error', 'prompt text', 'error first\nerror second')
    expect(wrapper.text()).toContain('✗')
    expect(wrapper.text()).toContain('error first')
    expect(wrapper.text()).not.toContain('error second')
  })

  it('点击卡片在折叠与展开之间切换', async () => {
    const { wrapper } = mountCard('sub-1', 'done', 'first line\nsecond line', 'r1\nr2')
    expect(wrapper.text()).not.toContain('second line')
    await wrapper.trigger('click')
    expect(wrapper.text()).toContain('second line')
    expect(wrapper.text()).toContain('r2')
    await wrapper.trigger('click')
    expect(wrapper.text()).not.toContain('second line')
  })

  it('点击 [show] 按钮调用 setActiveSubagent', async () => {
    const { store, wrapper } = mountCard('sub-1', 'done', 'prompt', 'result')
    const btn = wrapper.findAll('button').find((b) => b.text().includes('[show]'))
    expect(btn).toBeDefined()
    await btn!.trigger('click')
    expect(store.activeSubagentId).toBe('sub-1')
  })

  it('根元素含 fuchsia 主题样式类', () => {
    const { wrapper } = mountCard('sub-1', 'running', 'prompt')
    expect(wrapper.classes().join(' ')).toContain('fuchsia')
  })
})
