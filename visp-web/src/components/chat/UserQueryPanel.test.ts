import { beforeEach, describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useChat } from '../../composables/useChat'
import type { Message } from '../../stores/chat'
import UserQueryPanel from './UserQueryPanel.vue'

vi.mock('../../composables/useChat', () => ({
  useChat: vi.fn(),
}))

let nextMessageId = 1

function makeQueryMsg(overrides: Partial<Message> = {}): Message {
  return {
    id: nextMessageId++,
    type: 'user_query',
    content: 'Continue?',
    queryId: 'q1',
    options: ['Yes', 'No'],
    allowOther: true,
    answered: false,
    timestamp: Date.now(),
    ...overrides,
  }
}

describe('UserQueryPanel', () => {
  const respondToQuery = vi.fn()

  beforeEach(() => {
    nextMessageId = 1
    setActivePinia(createPinia())
    vi.clearAllMocks()
    vi.mocked(useChat).mockReturnValue({ respondToQuery } as unknown as ReturnType<typeof useChat>)
  })

  it('未答态：渲染问题文本 + 所有选项按钮', () => {
    const wrapper = mount(UserQueryPanel, { props: { msg: makeQueryMsg() } })

    expect(wrapper.text()).toContain('Continue?')
    const buttons = wrapper.findAll('.query-option-btn')
    expect(buttons).toHaveLength(2)
    expect(buttons[0]!.text()).toBe('Yes')
    expect(buttons[1]!.text()).toBe('No')
  })

  it('未答态点击选项 → respondToQuery(queryId, index)', async () => {
    const wrapper = mount(UserQueryPanel, { props: { msg: makeQueryMsg() } })

    await wrapper.findAll('.query-option-btn')[1]!.trigger('click')

    expect(respondToQuery).toHaveBeenCalledWith('q1', 1)
  })

  it('allowOther 未答态：显示 textarea + Submit，提交调 respondToQuery(-1, text)', async () => {
    const wrapper = mount(UserQueryPanel, { props: { msg: makeQueryMsg() } })

    const textarea = wrapper.find('textarea')
    expect(textarea.exists()).toBe(true)
    await textarea.setValue('custom reply')

    const submitBtn = wrapper.findAll('button').find((b) => b.text() === 'Submit')
    expect(submitBtn).toBeDefined()
    await submitBtn!.trigger('click')

    expect(respondToQuery).toHaveBeenCalledWith('q1', -1, 'custom reply')
  })

  it('allowOther=false 时不显示 textarea', () => {
    const wrapper = mount(UserQueryPanel, { props: { msg: makeQueryMsg({ allowOther: false }) } })

    expect(wrapper.find('textarea').exists()).toBe(false)
  })

  it('已答态：选中项高亮 + "已选择"标注，其他项不高亮', () => {
    const wrapper = mount(UserQueryPanel, {
      props: { msg: makeQueryMsg({ answered: true, selectedIndex: 1 }) },
    })

    const rows = wrapper.findAll('.query-option')
    expect(rows).toHaveLength(2)
    // 选中项高亮（blue 样式）并显示"已选择"
    expect(rows[1]!.classes().join(' ')).toMatch(/blue/)
    expect(rows[1]!.text()).toContain('已选择')
    // 未选中项不高亮、无"已选择"
    expect(rows[0]!.classes().join(' ')).not.toMatch(/blue/)
    expect(rows[0]!.text()).not.toContain('已选择')
  })

  it('已答态自定义：selectedIndex=-1 → 显示自定义文本', () => {
    const wrapper = mount(UserQueryPanel, {
      props: { msg: makeQueryMsg({ answered: true, selectedIndex: -1, customText: 'my text' }) },
    })

    expect(wrapper.text()).toContain('你回复: my text')
  })

  it('工具审批：options 为空时回退 Allow once/Deny/Always allow', () => {
    const wrapper = mount(UserQueryPanel, {
      props: { msg: makeQueryMsg({ options: [] }) },
    })

    const texts = wrapper.findAll('.query-option-btn').map((b) => b.text())
    expect(texts).toEqual(['Allow once', 'Deny', 'Always allow'])
  })
})
