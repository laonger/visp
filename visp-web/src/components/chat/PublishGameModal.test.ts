import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { shallowMount, flushPromises } from '@vue/test-utils'
import type { PublishResult } from '../../api/types'

const { publishGameMock } = vi.hoisted(() => ({
  publishGameMock: vi.fn(),
}))

vi.mock('../../api/client', () => ({
  publishGame: publishGameMock,
}))

import PublishGameModal from './PublishGameModal.vue'

const sampleResult: PublishResult = {
  gameId: 'g-1',
  name: 'My Game',
  playUrl: 'http://localhost:8080/play/g-1',
  zipUrl: 'http://localhost:8080/zip/g-1.zip',
  createdAt: '2026-08-14T00:00:00Z',
}

function makeFile(name = 'cover.png', type = 'image/png'): File {
  return new File(['data'], name, { type })
}

function mountModal(defaultName = 'my-game') {
  return shallowMount(PublishGameModal, {
    props: { sessionId: 's1', defaultName },
  })
}

async function selectCover(wrapper: ReturnType<typeof mountModal>, file: File) {
  const input = wrapper.find('input[type="file"]')
  Object.defineProperty(input.element, 'files', { value: [file], configurable: true })
  await input.trigger('change')
}

describe('PublishGameModal', () => {
  beforeEach(() => {
    publishGameMock.mockReset()
    // happy-dom 的 URL.createObjectURL 依赖 Node 端不存在的 super 方法，
    // 必须在测试中 mock。
    vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:mock')
  })

  afterEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
  })

  // happy-dom 的 fetch 不支持 data: URL，截图转 File 依赖 fetch，
  // 必须 mock 返回一个 png Blob。
  function stubDataUrlFetch() {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      blob: () => Promise.resolve(new Blob(['png-bytes'], { type: 'image/png' })),
    })
    vi.stubGlobal('fetch', fetchMock)
    return fetchMock
  }

  it('渲染默认 game_name（值等于 defaultName prop）', () => {
    const wrapper = mountModal('my-project')
    const input = wrapper.find('.game-name-input')
    expect((input.element as HTMLInputElement).value).toBe('my-project')
  })

  it('修改 game_name 后提交时 publishGame 收到修改后的值', async () => {
    const wrapper = mountModal('my-project')
    await wrapper.find('.game-name-input').setValue('new-name')
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(publishGameMock).toHaveBeenCalledWith('s1', 'new-name', undefined)
  })

  it('选择封面文件：提交收到 File 并显示预览', async () => {
    const file = makeFile()
    const wrapper = mountModal()
    await selectCover(wrapper, file)

    const preview = wrapper.find('.cover-preview')
    expect(preview.exists()).toBe(true)
    expect(preview.attributes('src')).toBe('blob:mock')

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(publishGameMock).toHaveBeenCalledWith('s1', 'my-game', file)
  })

  it('不选封面提交：publishGame 收到 undefined cover', async () => {
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(publishGameMock).toHaveBeenCalledWith('s1', 'my-game', undefined)
  })

  it('传入 coverDataUrl：转 Blob File 作为 cover 提交并显示预览', async () => {
    stubDataUrlFetch()
    const wrapper = shallowMount(PublishGameModal, {
      props: {
        sessionId: 's1',
        defaultName: 'my-game',
        coverDataUrl: 'data:image/png;base64,AAAA',
      },
    })
    await flushPromises()

    const preview = wrapper.find('.cover-preview')
    expect(preview.exists()).toBe(true)
    expect(preview.attributes('src')).toBe('blob:mock')

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    const call = publishGameMock.mock.calls[0] as [string, string, File]
    expect(call[0]).toBe('s1')
    expect(call[2]).toBeInstanceOf(File)
    expect(call[2].name).toBe('cover.png')
    expect(call[2].type).toContain('png')
  })

  it('截图后手动选择封面：手动文件覆盖截图 cover', async () => {
    stubDataUrlFetch()
    const wrapper = shallowMount(PublishGameModal, {
      props: {
        sessionId: 's1',
        defaultName: 'my-game',
        coverDataUrl: 'data:image/png;base64,AAAA',
      },
    })
    await flushPromises()

    await selectCover(wrapper, makeFile('manual.png'))

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    // happy-dom 下 input.files 读取不保证与传入 File 同引用，按内容断言
    // （截图 cover 文件名为 cover.png，手动文件名为 manual.png → 证明手动覆盖生效）
    const call = publishGameMock.mock.calls[0] as [string, string, File]
    expect(call[2].name).toBe('manual.png')
    expect(call[2].type).toContain('png')
  })

  it('coverDataUrl 转换失败（fetch 抛错）：回退无封面，publishGame 收到 undefined', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('network down')))
    const wrapper = shallowMount(PublishGameModal, {
      props: {
        sessionId: 's1',
        defaultName: 'my-game',
        coverDataUrl: 'data:image/png;base64,AAAA',
      },
    })
    await flushPromises()

    expect(wrapper.find('.cover-preview').exists()).toBe(false)

    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(publishGameMock).toHaveBeenCalledWith('s1', 'my-game', undefined)
  })

  it('成功：显示 playUrl 链接（href 正确）与游戏名', async () => {
    publishGameMock.mockResolvedValue(sampleResult)
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    const link = wrapper.find('.publish-success a')
    expect(link.exists()).toBe(true)
    expect(link.attributes('href')).toBe('http://localhost:8080/play/g-1')
    expect(link.attributes('target')).toBe('_blank')
    expect(wrapper.find('.publish-success').text()).toContain('My Game')
  })

  it('422 错误：显示"未找到封面图"提示且弹窗未关闭', async () => {
    publishGameMock.mockRejectedValue(
      Object.assign(new Error('HTTP 422: no cover found'), { status: 422 }),
    )
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.find('.publish-error').text()).toContain('未找到封面图，请选择一张封面图片')
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('其他错误（400）：显示 error.message', async () => {
    publishGameMock.mockRejectedValue(new Error('HTTP 400: bad game name'))
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.find('.publish-error').text()).toContain('HTTP 400: bad game name')
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('loading 中：发布按钮 disabled 且显示 loading 文案', async () => {
    let resolvePublish!: (v: PublishResult) => void
    publishGameMock.mockImplementation(
      () => new Promise<PublishResult>((resolve) => (resolvePublish = resolve)),
    )
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    const btn = wrapper.find('.publish-btn')
    expect(btn.attributes('disabled')).toBeDefined()
    expect(btn.text()).toContain('发布中')

    resolvePublish(sampleResult)
    await flushPromises()
  })

  it('点击顶部 ✕ 关闭按钮 emit close', async () => {
    const wrapper = mountModal()
    await wrapper.find('.modal-close-x').trigger('click')
    expect(wrapper.emitted('close')).toBeTruthy()
  })

  it('提交成功后不自动关闭（close 未被 emit）', async () => {
    publishGameMock.mockResolvedValue(sampleResult)
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    expect(wrapper.find('.publish-success').exists()).toBe(true)
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('成功后：发布按钮 disabled，防止重复上传', async () => {
    publishGameMock.mockResolvedValue(sampleResult)
    const wrapper = mountModal()
    await wrapper.find('.publish-btn').trigger('click')
    await flushPromises()

    const btn = wrapper.find('.publish-btn')
    expect(btn.attributes('disabled')).toBeDefined()
  })
})
