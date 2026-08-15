import { afterEach, describe, expect, it, vi } from 'vitest'
import { captureFrame } from './captureFrame'

function makeIframe() {
  const postMessage = vi.fn()
  const iframe = { contentWindow: { postMessage } } as unknown as HTMLIFrameElement
  return { iframe, postMessage }
}

function sendCaptureResult(data: Record<string, unknown>) {
  window.dispatchEvent(new MessageEvent('message', { data }))
}

describe('captureFrame', () => {
  afterEach(() => {
    vi.restoreAllMocks()
    vi.useRealTimers()
  })

  it('收到 visp-capture-result(dataUrl) → resolve dataUrl', async () => {
    const { iframe } = makeIframe()
    const promise = captureFrame(iframe)

    sendCaptureResult({ type: 'visp-capture-result', dataUrl: 'data:image/png;base64,AAA' })

    await expect(promise).resolves.toEqual({ dataUrl: 'data:image/png;base64,AAA' })
  })

  it('收到 visp-capture-result(error) → resolve error', async () => {
    const { iframe } = makeIframe()
    const promise = captureFrame(iframe)

    sendCaptureResult({ type: 'visp-capture-result', error: 'SecurityError: tainted canvas' })

    await expect(promise).resolves.toEqual({ error: 'SecurityError: tainted canvas' })
  })

  it('忽略无关消息，等待正确类型的响应', async () => {
    const { iframe } = makeIframe()
    const promise = captureFrame(iframe)

    sendCaptureResult({ type: 'other-message' })
    sendCaptureResult({ dataUrl: 'data:image/png;base64,BBB' })
    sendCaptureResult({ type: 'visp-capture-result', dataUrl: 'data:image/png;base64,CCC' })

    await expect(promise).resolves.toEqual({ dataUrl: 'data:image/png;base64,CCC' })
  })

  it('超时无响应 → resolve { error: timeout }', async () => {
    vi.useFakeTimers()
    const { iframe } = makeIframe()
    const promise = captureFrame(iframe, 2000)

    vi.advanceTimersByTime(2000)

    await expect(promise).resolves.toEqual({ error: 'timeout' })
  })

  it('以 ({ type: visp-capture }, *) 调用 postMessage', async () => {
    const { iframe, postMessage } = makeIframe()
    const promise = captureFrame(iframe)

    expect(postMessage).toHaveBeenCalledWith({ type: 'visp-capture' }, '*')

    sendCaptureResult({ type: 'visp-capture-result', dataUrl: 'd' })
    await promise
  })

  it('超时后移除监听器，不再响应', async () => {
    vi.useFakeTimers()
    const { iframe } = makeIframe()
    const promise = captureFrame(iframe, 1000)

    vi.advanceTimersByTime(1000)
    await expect(promise).resolves.toEqual({ error: 'timeout' })

    // 超时后即使收到结果也不再改变已 resolve 的结果
    sendCaptureResult({ type: 'visp-capture-result', dataUrl: 'late' })
    await expect(promise).resolves.toEqual({ error: 'timeout' })
  })
})
