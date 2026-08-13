import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { shallowMount } from '@vue/test-utils'
import DirectoryPicker from './DirectoryPicker.vue'

// window.__TAURI_INTERNALS__ is stubbed globally in src/test/setup.ts so that
// DirectoryPicker evaluates `isTauri = true` at import time (native path).
const emitMock = vi.hoisted(() => ({
  open: vi.fn(),
}))

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: (...args: unknown[]) => emitMock.open(...args),
}))

describe('DirectoryPicker', () => {
  beforeEach(() => {
    emitMock.open.mockReset()
  })

  // pickWithNativeDialog() awaits a dynamic import + the IPC call, so flush
  // several microtask rounds and a macrotask before asserting.
  async function flush() {
    await nextTick()
    await nextTick()
    await new Promise((r) => setTimeout(r, 10))
    await nextTick()
  }

  it('emits select with the chosen path when native dialog resolves', async () => {
    emitMock.open.mockResolvedValue('/chosen/dir')
    const wrapper = shallowMount(DirectoryPicker, {
      props: { show: false },
    })
    await wrapper.setProps({ show: true })
    await flush()

    expect(wrapper.emitted('select')).toBeTruthy()
    expect(wrapper.emitted('select')![0]).toEqual(['/chosen/dir'])
  })

  it('emits close when the native dialog rejects (e.g. busy during reasoning)', async () => {
    // Regression: a rejected dialog IPC call previously left the async
    // handleOpen() hanging forever, so the "Opening system folder picker…"
    // panel never closed.
    emitMock.open.mockRejectedValue(new Error('IPC channel busy'))
    const wrapper = shallowMount(DirectoryPicker, {
      props: { show: false },
    })
    await wrapper.setProps({ show: true })
    await flush()

    expect(wrapper.emitted('close')).toBeTruthy()
  })

  it('does not open a second dialog while one is already pending', async () => {
    let resolveOpen: (v: string | null) => void = () => {}
    emitMock.open.mockImplementation(
      () => new Promise<string | null>((resolve) => (resolveOpen = resolve)),
    )
    const wrapper = shallowMount(DirectoryPicker, {
      props: { show: false },
    })
    await wrapper.setProps({ show: true })
    await nextTick()
    await nextTick()
    // Simulate a repeated show-toggling while the first dialog is pending
    await wrapper.setProps({ show: false })
    await wrapper.setProps({ show: true })
    await nextTick()
    await new Promise((r) => setTimeout(r, 10))
    await nextTick()

    expect(emitMock.open).toHaveBeenCalledTimes(1)
    resolveOpen('/first/dir')
    await flush()
    expect(wrapper.emitted('select')![0]).toEqual(['/first/dir'])
  })
})
