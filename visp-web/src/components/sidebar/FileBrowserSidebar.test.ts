import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import FileBrowserSidebar from './FileBrowserSidebar.vue'
import type { ProjectFileEntry, ProjectFilesResult } from '../../api/types'
import { useFileBrowserStore } from '../../stores/fileBrowser'

const { fetchProjectFilesMock } = vi.hoisted(() => ({
  fetchProjectFilesMock: vi.fn(),
}))

vi.mock('../../api/client', () => ({
  fetchProjectFiles: fetchProjectFilesMock,
}))

function makeResult(overrides: Partial<ProjectFilesResult> = {}): ProjectFilesResult {
  return {
    current: '',
    parent: '',
    entries: [],
    ...overrides,
  }
}

function entry(name: string, path: string, kind: ProjectFileEntry['kind']): ProjectFileEntry {
  return { name, path, kind }
}

describe('FileBrowserSidebar', () => {
  beforeEach(() => {
    fetchProjectFilesMock.mockReset()
    setActivePinia(createPinia())
  })

  it('sessionId 为 null 时显示空态提示且不请求', () => {
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: null },
    })

    expect(wrapper.text()).toContain('请先选择一个会话')
    expect(fetchProjectFilesMock).not.toHaveBeenCalled()
  })

  it('有 sessionId 时加载项目根目录并渲染带图标的条目', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        current: '',
        parent: '',
        entries: [
          entry('src', 'src', 'dir'),
          entry('main.js', 'main.js', 'text'),
          entry('logo.png', 'logo.png', 'image'),
          entry('data.bin', 'data.bin', 'other'),
        ],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    expect(fetchProjectFilesMock).toHaveBeenCalledWith('s1', undefined)
    const text = wrapper.text()
    expect(text).toContain('📁')
    expect(text).toContain('📄')
    expect(text).toContain('🖼')
    expect(text).toContain('❓')
    expect(text).toContain('src')
    expect(text).toContain('main.js')
    expect(text).toContain('logo.png')
    expect(text).toContain('data.bin')
  })

  it('点击目录进入子目录并重新加载', async () => {
    fetchProjectFilesMock
      .mockResolvedValueOnce(
        makeResult({
          current: '',
          parent: '',
          entries: [entry('src', 'src', 'dir')],
        }),
      )
      .mockResolvedValueOnce(
        makeResult({
          current: 'src',
          parent: '',
          entries: [entry('main.js', 'src/main.js', 'text')],
        }),
      )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    await wrapper.find('.file-entry-dir').trigger('click')
    await flushPromises()

    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s1', 'src')
    expect(wrapper.text()).toContain('main.js')
  })

  it('parent 非空时显示上级按钮，点击返回', async () => {
    fetchProjectFilesMock
      .mockResolvedValueOnce(
        makeResult({
          current: 'src',
          parent: '',
          entries: [entry('components', 'src/components', 'dir')],
        }),
      )
      .mockResolvedValueOnce(
        makeResult({
          current: 'src/components',
          parent: 'src',
          entries: [entry('App.js', 'src/components/App.js', 'text')],
        }),
      )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    // 根目录下 parent 为空 → 无上级按钮
    expect(wrapper.find('.up-btn').exists()).toBe(false)

    // 进入 src/components → parent = "src" → 显示上级按钮
    await wrapper.find('.file-entry-dir').trigger('click')
    await flushPromises()
    const upBtn = wrapper.find('.up-btn')
    expect(upBtn.exists()).toBe(true)

    await upBtn.trigger('click')
    await flushPromises()

    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s1', 'src')
    expect(wrapper.text()).toContain('components')
  })

  it('sessionId 变化时重置到根目录重新加载', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        current: 'src',
        parent: '',
        entries: [entry('main.js', 'src/main.js', 'text')],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()
    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s1', undefined)

    await wrapper.setProps({ sessionId: 's2' })
    await flushPromises()

    // 重置到根目录：以 undefined 重新加载新会话
    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s2', undefined)
    expect(fetchProjectFilesMock).toHaveBeenCalledTimes(2)
  })

  it('点击 text/image 文件 emit preview', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        entries: [
          entry('main.js', 'src/main.js', 'text'),
          entry('logo.png', 'src/logo.png', 'image'),
        ],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    const fileRows = wrapper.findAll('.file-entry-file')
    expect(fileRows).toHaveLength(2)

    await fileRows[0]!.trigger('click')
    expect(wrapper.emitted('preview')![0]).toEqual([
      { path: 'src/main.js', name: 'main.js', kind: 'text' },
    ])

    await fileRows[1]!.trigger('click')
    expect(wrapper.emitted('preview')![1]).toEqual([
      { path: 'src/logo.png', name: 'logo.png', kind: 'image' },
    ])
  })

  it('点击 other 文件不 emit preview，提示暂不支持', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        entries: [entry('data.bin', 'data.bin', 'other')],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    await wrapper.find('.file-entry-file').trigger('click')

    expect(wrapper.emitted('preview')).toBeUndefined()
    expect(wrapper.text()).toContain('暂不支持预览')
  })

  it('加载失败（404）时显示错误提示', async () => {
    fetchProjectFilesMock.mockRejectedValue(new Error('HTTP 404: not found'))
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    expect(wrapper.text()).toContain('HTTP 404')
  })

  it('fileBrowserStore.pendingDir 非空时定位加载对应目录', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        current: 'src',
        parent: '',
        entries: [entry('main.js', 'src/main.js', 'text')],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    useFileBrowserStore().pendingDir = 'src'
    await flushPromises()

    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s1', 'src')
    expect(wrapper.text()).toContain('main.js')
  })

  it('pendingDir 消费后清空，不重复加载', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        current: 'src',
        parent: '',
        entries: [entry('main.js', 'src/main.js', 'text')],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()
    expect(fetchProjectFilesMock).toHaveBeenCalledTimes(1)

    useFileBrowserStore().pendingDir = 'src'
    await flushPromises()

    expect(fetchProjectFilesMock).toHaveBeenCalledTimes(2)
    expect(useFileBrowserStore().pendingDir).toBeNull()
    // 再次 flush 不应因 pendingDir 残留而重复加载
    await flushPromises()
    expect(fetchProjectFilesMock).toHaveBeenCalledTimes(2)
  })

  it('pendingDir 为 null 时正常加载根目录', async () => {
    fetchProjectFilesMock.mockResolvedValue(
      makeResult({
        current: '',
        parent: '',
        entries: [entry('main.js', 'main.js', 'text')],
      }),
    )
    const wrapper = shallowMount(FileBrowserSidebar, {
      props: { sessionId: 's1' },
    })
    await flushPromises()

    expect(useFileBrowserStore().pendingDir).toBeNull()
    expect(fetchProjectFilesMock).toHaveBeenLastCalledWith('s1', undefined)
    expect(wrapper.text()).toContain('main.js')
  })
})
