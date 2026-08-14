// @vitest-environment jsdom
// Uses jsdom so DOMPurify behaves like the real browser (see markdown.test.ts
// header for why happy-dom breaks DOMPurify).
import { describe, it, expect, beforeAll } from 'vitest'
import { mount } from '@vue/test-utils'
import { markdownReady } from '../../utils/markdown'
import AssistantMessage from './AssistantMessage.vue'
import type { Message } from '../../stores/chat'

function makeMsg(content: string, overrides: Partial<Message> = {}): Message {
  return {
    id: 1,
    type: 'assistant',
    content,
    timestamp: Date.now(),
    ...overrides,
  }
}

beforeAll(async () => {
  await markdownReady
})

describe('AssistantMessage', () => {
  it('case1: 渲染 GFM 表格为 <table>', () => {
    const wrapper = mount(AssistantMessage, {
      props: { msg: makeMsg('|a|b|\n|-|-|\n|1|2|\n') },
    })
    expect(wrapper.find('table').exists()).toBe(true)
    expect(wrapper.find('th').text()).toBe('a')
  })

  it('case2: 注入 <script> 被 DOMPurify 消毒', () => {
    const wrapper = mount(AssistantMessage, {
      props: { msg: makeMsg('<script>alert(1)</script>hello') },
    })
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('hello')
  })

  it('case2b: <img onerror> 事件属性被移除', () => {
    const wrapper = mount(AssistantMessage, {
      props: { msg: makeMsg('<img src=x onerror=alert(1)>') },
    })
    expect(wrapper.html()).not.toContain('onerror')
  })
})
