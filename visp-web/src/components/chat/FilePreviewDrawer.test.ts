// @vitest-environment jsdom
//
// jsdom (not happy-dom) so DOMPurify works the same way as in markdown.test.ts
// when the markdown branch renders via renderMarkdown.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'
import { markdownReady } from '../../utils/markdown'
import type { ProjectFileKind } from '../../api/types'
import FilePreviewDrawer from './FilePreviewDrawer.vue'

function file(name: string, path: string, kind: ProjectFileKind) {
  return { name, path, kind }
}

function mockFetchOk(text: string) {
  return vi.fn().mockResolvedValue({ ok: true, text: async () => text })
}

function mountDrawer(overrides: Record<string, unknown> = {}) {
  return shallowMount(FilePreviewDrawer, {
    props: {
      open: true,
      sessionId: 's1',
      file: file('main.js', 'src/main.js', 'text'),
      ...overrides,
    },
  })
}

describe('FilePreviewDrawer', () => {
  beforeAll(async () => {
    await markdownReady
  })

  beforeEach(() => {
    vi.stubGlobal('fetch', mockFetchOk(''))
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('open=false 时不渲染抽屉', () => {
    const wrapper = mountDrawer({ open: false })

    expect(wrapper.find('.file-preview-drawer').exists()).toBe(false)
  })

  it('图片文件渲染 <img>，src 含 /preview/ 与编码后的路径', () => {
    const wrapper = mountDrawer({ file: file('logo.png', 'src/logo.png', 'image') })

    const img = wrapper.find('img')
    expect(img.exists()).toBe(true)
    const src = img.attributes('src') ?? ''
    expect(src).toContain('/preview/')
    expect(src).toContain(encodeURIComponent('src/logo.png'))
  })

  it('文本文件 fetch 内容渲染为 <pre>', async () => {
    vi.stubGlobal('fetch', mockFetchOk('const x = 1'))
    const wrapper = mountDrawer()
    await flushPromises()

    const pre = wrapper.find('pre')
    expect(pre.exists()).toBe(true)
    expect(pre.text()).toContain('const x = 1')
    expect(wrapper.find('img').exists()).toBe(false)
  })

  it('markdown 文件渲染为 HTML（<h1>）而非 <pre>', async () => {
    vi.stubGlobal('fetch', mockFetchOk('# Hello'))
    const wrapper = mountDrawer({ file: file('README.md', 'README.md', 'text') })
    await flushPromises()

    expect(wrapper.html()).toContain('<h1')
    expect(wrapper.find('pre').exists()).toBe(false)
  })

  it('点击关闭按钮 emit close', async () => {
    const wrapper = mountDrawer()

    await wrapper.find('.close-btn').trigger('click')

    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('fetch 失败时显示错误提示', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('boom')))
    const wrapper = mountDrawer()
    await flushPromises()

    expect(wrapper.find('.preview-error').exists()).toBe(true)
    expect(wrapper.text()).toContain('boom')
  })

  it('Header 显示文件名', () => {
    const wrapper = mountDrawer({ file: file('notes.txt', 'notes.txt', 'text') })

    expect(wrapper.text()).toContain('notes.txt')
  })

  it('kind=other 显示不可预览提示', () => {
    const wrapper = mountDrawer({ file: file('data.bin', 'data.bin', 'other') })

    expect(wrapper.text()).toContain('暂不支持预览')
  })
})
