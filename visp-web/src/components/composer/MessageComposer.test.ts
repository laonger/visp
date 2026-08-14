import { describe, it, expect, vi, beforeEach } from 'vitest'
import { shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import MessageComposer from './MessageComposer.vue'

const sendMessageMock = vi.hoisted(() => vi.fn())
const setGamePreviewOpenMock = vi.hoisted(() => vi.fn())

vi.mock('vue-router', () => ({
  useRoute: vi.fn(() => ({ params: { id: 'session-1' } })),
  useRouter: vi.fn(() => ({ push: vi.fn() })),
}))

vi.mock('../../composables/useChat', () => ({
  useChat: vi.fn(() => ({
    store: { generating: false, messages: [], setGamePreviewOpen: setGamePreviewOpenMock },
    sendMessage: sendMessageMock,
    sendCancel: vi.fn(),
  })),
}))

vi.mock('../../composables/useSessions', () => ({
  useSessions: vi.fn(() => ({
    sessions: { value: [] },
    createSession: { mutate: vi.fn() },
  })),
}))

vi.mock('../../composables/useModels', () => ({
  useModels: vi.fn(() => ({ models: { value: [] } })),
}))

vi.mock('../../utils/commands', () => ({
  SLASH_COMMANDS: [],
  filterCommands: vi.fn(() => []),
}))

describe('MessageComposer IME handling', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    sendMessageMock.mockReset()
    setGamePreviewOpenMock.mockReset()
  })

  it('does not send when Enter confirms an IME candidate (keyCode 229)', async () => {
    const wrapper = shallowMount(MessageComposer)
    const textarea = wrapper.find('textarea')
    await textarea.setValue('你好')

    // IME confirm-Enter: browsers often report isComposing=false but
    // keyCode=229 for the candidate-selection Enter.
    await textarea.trigger('keydown', { key: 'Enter', keyCode: 229, isComposing: false })
    await nextTick()

    expect(sendMessageMock).not.toHaveBeenCalled()
  })

  it('does not send while composition is in progress', async () => {
    const wrapper = shallowMount(MessageComposer)
    const textarea = wrapper.find('textarea')
    await textarea.setValue('nihao')

    // Composition active → Enter must be ignored
    await textarea.trigger('compositionstart')
    await textarea.trigger('keydown', { key: 'Enter', isComposing: true })
    await nextTick()

    expect(sendMessageMock).not.toHaveBeenCalled()
  })

  it('sends on a plain Enter without IME', async () => {
    const wrapper = shallowMount(MessageComposer)
    const textarea = wrapper.find('textarea')
    await textarea.setValue('hello')
    await textarea.trigger('keydown', { key: 'Enter', keyCode: 13, isComposing: false })
    await nextTick()

    expect(sendMessageMock).toHaveBeenCalledWith('hello', 'session-1')
  })

  it('does not send when Enter confirms composition and manual flag is still set', async () => {
    const wrapper = shallowMount(MessageComposer)
    const textarea = wrapper.find('textarea')
    await textarea.setValue('你好')

    // compositionstart → compositionend (reset deferred to rAF) → Enter keydown
    await textarea.trigger('compositionstart')
    await textarea.trigger('compositionend')
    await textarea.trigger('keydown', { key: 'Enter', keyCode: 13, isComposing: false })
    await nextTick()

    expect(sendMessageMock).not.toHaveBeenCalled()
  })
})

describe('MessageComposer preview game button', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    sendMessageMock.mockReset()
    setGamePreviewOpenMock.mockReset()
  })

  it('renders a preview button with 预览 text', () => {
    const wrapper = shallowMount(MessageComposer)
    const previewBtn = wrapper
      .findAll('button')
      .find(b => b.attributes('title') === 'Preview game')
    expect(previewBtn).toBeDefined()
    expect(previewBtn!.text()).toContain('预览')
  })

  it('opens the game preview drawer when clicked', async () => {
    const wrapper = shallowMount(MessageComposer)
    const previewBtn = wrapper
      .findAll('button')
      .find(b => b.attributes('title') === 'Preview game')
    await previewBtn!.trigger('click')
    await nextTick()

    expect(setGamePreviewOpenMock).toHaveBeenCalledTimes(1)
    expect(setGamePreviewOpenMock).toHaveBeenCalledWith(true)
  })
})
