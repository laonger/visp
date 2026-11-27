import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import UpdateRequiredOverlay from './UpdateRequiredOverlay.vue'
import { useUpdateStore } from '../../stores/update'

const { openDownloadUrlMock } = vi.hoisted(() => ({
  openDownloadUrlMock: vi.fn(),
}))

vi.mock('../../api/update', () => ({
  openDownloadUrl: openDownloadUrlMock,
}))

const DOWNLOAD_URL = 'https://example.com/app.zip'

function requiredStore() {
  const store = useUpdateStore()
  store.$patch({
    status: 'required',
    version: '0.6.0',
    downloadUrl: DOWNLOAD_URL,
    releaseNotes: 'Critical security fix',
    forceUpdate: true,
  })
  return store
}

describe('UpdateRequiredOverlay', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    openDownloadUrlMock.mockReset()
  })

  it('required 状态渲染版本号与 release notes', () => {
    requiredStore()
    const wrapper = mount(UpdateRequiredOverlay)

    expect(wrapper.text()).toContain('发现新版本 v0.6.0')
    expect(wrapper.text()).toContain('Critical security fix')
    // 没有「暂不更新」/关闭按钮，唯一动作是立即更新
    expect(wrapper.findAll('button')).toHaveLength(1)
    expect(wrapper.find('button').text()).toBe('立即更新')

    wrapper.unmount()
  })

  it('Esc 等按键被拦截且不会关闭遮罩', async () => {
    const store = requiredStore()
    const wrapper = mount(UpdateRequiredOverlay)

    const esc = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true })
    window.dispatchEvent(esc)
    const tab = new KeyboardEvent('keydown', { key: 'Tab', cancelable: true })
    window.dispatchEvent(tab)

    expect(esc.defaultPrevented).toBe(true)
    expect(tab.defaultPrevented).toBe(true)
    expect(store.status).toBe('required')
    expect(wrapper.find('button').text()).toBe('立即更新')

    wrapper.unmount()
  })

  it('点击遮罩不会关闭', async () => {
    const store = requiredStore()
    const wrapper = mount(UpdateRequiredOverlay)

    await wrapper.trigger('click')
    expect(store.status).toBe('required')
    expect(wrapper.find('button').exists()).toBe(true)

    wrapper.unmount()
  })

  it('立即更新调用 openDownloadUrl 且保持阻断态', async () => {
    const store = requiredStore()
    const wrapper = mount(UpdateRequiredOverlay)

    await wrapper.find('button').trigger('click')
    await flushPromises()

    expect(openDownloadUrlMock).toHaveBeenCalledWith(DOWNLOAD_URL)
    expect(store.status).toBe('required')

    wrapper.unmount()
  })

  it('downloadUrl 为 null 时立即更新按钮禁用', () => {
    const store = useUpdateStore()
    store.$patch({ status: 'required', version: '0.6.0', downloadUrl: null, forceUpdate: true })
    const wrapper = mount(UpdateRequiredOverlay)

    expect(wrapper.find('button').attributes('disabled')).toBeDefined()

    wrapper.unmount()
  })

  it('非 required 状态不渲染', () => {
    useUpdateStore()
    const wrapper = mount(UpdateRequiredOverlay)

    expect(wrapper.find('h2').exists()).toBe(false)
    expect(wrapper.text()).toBe('')

    wrapper.unmount()
  })
})
