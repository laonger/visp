// @vitest-environment jsdom
// Uses jsdom so DOMPurify behaves like the real browser (see markdown.test.ts
// header for why happy-dom breaks DOMPurify).
import { describe, it, expect, beforeAll, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import { markdownReady } from '../../utils/markdown'
import StreamingText from './StreamingText.vue'

beforeAll(async () => {
  await markdownReady
})

describe('StreamingText', () => {
  it('case1: 流式文本正常渲染（markdown 基础语法）', () => {
    const wrapper = mount(StreamingText, { props: { text: '# Hi' } })
    expect(wrapper.find('h1').exists()).toBe(true)
    expect(wrapper.find('.streaming-marquee').exists()).toBe(true)
  })

  it('case2: 节流逻辑——leading-edge 立即渲染，100ms 内合并', async () => {
    vi.useFakeTimers()
    const wrapper = mount(StreamingText, { props: { text: 'a' } })
    // 首帧立即渲染
    expect(wrapper.find('p').text()).toBe('a')
    await wrapper.setProps({ text: 'ab' })
    await wrapper.setProps({ text: 'abc' })
    // 节流中：保持首帧内容，不更新
    expect(wrapper.find('p').text()).toBe('a')
    await vi.advanceTimersByTimeAsync(100)
    // trailing flush：显示最终文本
    expect(wrapper.find('p').text()).toBe('abc')
    vi.useRealTimers()
  })

  it('case3: 注入 <script> 被消毒', () => {
    const wrapper = mount(StreamingText, {
      props: { text: '<script>alert(1)</script>safe' },
    })
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('safe')
  })
})
