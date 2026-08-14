import { beforeEach, describe, expect, it } from 'vitest'
import { shallowMount, type VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick, type Component } from 'vue'
import AppLayout from './AppLayout.vue'
import SessionSidebar from '../sidebar/SessionSidebar.vue'
import FileBrowserSidebar from '../sidebar/FileBrowserSidebar.vue'
import TodoSidebar from '../sidebar/TodoSidebar.vue'
import { useChatStore } from '../../stores/chat'
import { useFileBrowserStore } from '../../stores/fileBrowser'

// v-show renders as style="display: none" on the (stubbed) component root.
// isVisible() is unreliable for stubs, so assert the style attribute instead.
function isHidden(wrapper: VueWrapper, comp: Component) {
  const style = wrapper.findComponent(comp).attributes('style') ?? ''
  return style.includes('display: none')
}

describe('AppLayout', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('默认显示会话列表，文件浏览隐藏', () => {
    const wrapper = shallowMount(AppLayout)

    expect(isHidden(wrapper, SessionSidebar)).toBe(false)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(true)
  })

  it('点击"文件"tab 切到文件浏览', async () => {
    const wrapper = shallowMount(AppLayout)

    await wrapper.find('.tab-files').trigger('click')

    expect(isHidden(wrapper, SessionSidebar)).toBe(true)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(false)
    expect(useFileBrowserStore().view).toBe('files')
  })

  it('fileBrowserStore.switchView 驱动 tab 渲染', async () => {
    const store = useFileBrowserStore()
    const wrapper = shallowMount(AppLayout)

    store.switchView('files')
    await nextTick()

    expect(isHidden(wrapper, SessionSidebar)).toBe(true)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(false)
  })

  it('fileBrowserStore.openPath 自动切到文件浏览 tab', async () => {
    const store = useFileBrowserStore()
    const wrapper = shallowMount(AppLayout)

    store.openPath('src/main.js', 'main.js')
    await nextTick()

    expect(isHidden(wrapper, SessionSidebar)).toBe(true)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(false)
    expect(store.view).toBe('files')
  })

  it('点击"会话"tab 切回会话列表', async () => {
    const wrapper = shallowMount(AppLayout)

    await wrapper.find('.tab-files').trigger('click')
    await wrapper.find('.tab-sessions').trigger('click')

    expect(isHidden(wrapper, SessionSidebar)).toBe(false)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(true)
  })

  it('tab 切换用 v-show 保留两个组件（DOM 不销毁）', async () => {
    const wrapper = shallowMount(AppLayout)

    await wrapper.find('.tab-files').trigger('click')
    await wrapper.find('.tab-sessions').trigger('click')

    // v-show 只切换 display，组件实例始终挂载
    expect(wrapper.findComponent(SessionSidebar).exists()).toBe(true)
    expect(wrapper.findComponent(FileBrowserSidebar).exists()).toBe(true)
  })

  it('将 chatStore.currentSessionId 传给 FileBrowserSidebar', () => {
    const store = useChatStore()
    store.currentSessionId = 's42'
    const wrapper = shallowMount(AppLayout)

    expect(wrapper.findComponent(FileBrowserSidebar).props('sessionId')).toBe('s42')
  })

  it('默认显示会话列表，TODO 隐藏', () => {
    const wrapper = shallowMount(AppLayout)

    expect(isHidden(wrapper, SessionSidebar)).toBe(false)
    expect(isHidden(wrapper, TodoSidebar)).toBe(true)
  })

  it('点击 TODO tab → TODO 显示，其他隐藏', async () => {
    const wrapper = shallowMount(AppLayout)

    await wrapper.find('.tab-todo').trigger('click')

    expect(isHidden(wrapper, SessionSidebar)).toBe(true)
    expect(isHidden(wrapper, FileBrowserSidebar)).toBe(true)
    expect(isHidden(wrapper, TodoSidebar)).toBe(false)
    expect(useFileBrowserStore().view).toBe('todo')
  })

  it('切回"会话"tab → 会话列表恢复', async () => {
    const wrapper = shallowMount(AppLayout)

    await wrapper.find('.tab-todo').trigger('click')
    await wrapper.find('.tab-sessions').trigger('click')

    expect(isHidden(wrapper, SessionSidebar)).toBe(false)
    expect(isHidden(wrapper, TodoSidebar)).toBe(true)
  })

  it('fileBrowserStore.switchView("todo") 驱动渲染', async () => {
    const store = useFileBrowserStore()
    const wrapper = shallowMount(AppLayout)

    store.switchView('todo')
    await nextTick()

    expect(isHidden(wrapper, SessionSidebar)).toBe(true)
    expect(isHidden(wrapper, TodoSidebar)).toBe(false)
  })

  it('将 chatStore.currentSessionId 传给 TodoSidebar', () => {
    const store = useChatStore()
    store.currentSessionId = 's42'
    const wrapper = shallowMount(AppLayout)

    expect(wrapper.findComponent(TodoSidebar).props('sessionId')).toBe('s42')
  })
})
