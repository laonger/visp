interface CaptureBridgeResult {
  type: 'visp-capture-result'
  dataUrl?: string
  error?: string
}

/// 通过截图桥请求 iframe 截图。
/// 父 → iframe：postMessage({ type: 'visp-capture' }, '*')
/// iframe → 父：postMessage({ type: 'visp-capture-result', dataUrl? | error? }, '*')
/// 超时（默认 2s）返回 { error: 'timeout' }；监听器在结束后移除。
export async function captureFrame(
  iframe: HTMLIFrameElement,
  timeoutMs = 2000,
): Promise<{ dataUrl: string } | { error: string }> {
  return new Promise((resolve) => {
    let timer: ReturnType<typeof setTimeout>

    function finish(result: { dataUrl: string } | { error: string }) {
      clearTimeout(timer)
      window.removeEventListener('message', onMessage)
      resolve(result)
    }

    function onMessage(event: MessageEvent) {
      const data = event.data as Partial<CaptureBridgeResult> | null
      if (!data || data.type !== 'visp-capture-result') return
      if (typeof data.dataUrl === 'string') {
        finish({ dataUrl: data.dataUrl })
      } else {
        finish({ error: typeof data.error === 'string' ? data.error : 'capture failed' })
      }
    }

    timer = setTimeout(() => finish({ error: 'timeout' }), timeoutMs)
    window.addEventListener('message', onMessage)
    iframe.contentWindow?.postMessage({ type: 'visp-capture' }, '*')
  })
}
