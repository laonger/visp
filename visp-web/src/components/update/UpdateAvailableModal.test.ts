import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import UpdateAvailableModal from './UpdateAvailableModal.vue'
import { useUpdateStore } from '../../stores/update'

const { openDownloadUrlMock } = vi.hoisted(() => ({
  openDownloadUrlMock: vi.fn(),
}))

vi.mock('../../api/update', () => ({
  openDownloadUrl: openDownloadUrlMock,
}))

const DOWNLOAD_URL = 'https://example.com/app.zip'

function availableStore() {
  const store = useUpdateStore()
  store.$patch({
    status: 'available',
    version: '0.7.0',
    downloadUrl: DOWNLOAD_URL,
    releaseNotes: 'Bug fixes',
    forceUpdate: false,
  })
  return store
}

describe('UpdateAvailableModal', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    openDownloadUrlMock.mockReset()
  })

  it('available 状态渲染版本号与 release notes', () => {
    availableStore()
    const wrapper = mount(UpdateAvailableModal)

    expect(wrapper.text()).toContain('发现新版本 v0.7.0')
    expect(wrapper.text()).toContain('Bug fixes')
    expect(wrapper.text()).toContain('暂不更新')
    expect(wrapper.text()).toContain('立即更新')

    wrapper.unmount()
  })

  it('点击「暂不更新」调用 dismiss 回到 idle', async () => {
    const store = availableStore()
    const wrapper = mount(UpdateAvailableModal)

    const dismissBtn = wrapper.findAll('button').find(b => b.text() === '暂不更新')
    await dismissBtn!.trigger('click')

    expect(store.status).toBe('idle')
    expect(wrapper.find('h2').exists()).toBe(false)

    wrapper.unmount()
  })

  it('Esc 关闭弹窗', async () => {
    const store = availableStore()
    const wrapper = mount(UpdateAvailableModal)

    const esc = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true })
    window.dispatchEvent(esc)

    expect(store.status).toBe('idle')

    wrapper.unmount()
  })

  it('立即更新调用 openDownloadUrl', async () => {
    availableStore()
    const wrapper = mount(UpdateAvailableModal)

    const updateBtn = wrapper.findAll('button').find(b => b.text() === '立即更新')
    await updateBtn!.trigger('click')
    await flushPromises()

    expect(openDownloadUrlMock).toHaveBeenCalledWith(DOWNLOAD_URL)

    wrapper.unmount()
  })

  it('downloadUrl 为 null 时立即更新按钮禁用', () => {
    const store = useUpdateStore()
    store.$patch({ status: 'available', version: '0.7.1', downloadUrl: null, forceUpdate: false })
    const wrapper = mount(UpdateAvailableModal)

    const updateBtn = wrapper.findAll('button').find(b => b.text() === '立即更新')
    expect(updateBtn!.attributes('disabled')).toBeDefined()

    wrapper.unmount()
  })

  it('非 available 状态不渲染', () => {
    useUpdateStore()
    const wrapper = mount(UpdateAvailableModal)

    expect(wrapper.find('h2').exists()).toBe(false)
    expect(wrapper.text()).toBe('')

    wrapper.unmount()
  })
})
