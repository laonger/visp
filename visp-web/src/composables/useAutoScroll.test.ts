import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useAutoScroll } from './useAutoScroll'

// rAF 手动控制：虚拟列表的行测量是异步的（ResizeObserver），scrollToBottom
// 需要在多帧内反复追滚，测试通过手动 flush 模拟每一帧。
const rafCallbacks: FrameRequestCallback[] = []
let rafId = 0

beforeEach(() => {
  rafCallbacks.length = 0
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    rafCallbacks.push(cb)
    return ++rafId
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

function flushRaf(): void {
  const cbs = rafCallbacks.splice(0)
  for (const cb of cbs) cb(0)
}

// 可控的滚动元素：scrollHeight 可增长（模拟虚拟行陆续测量完成），
// scrollTop 可读写（happy-dom 对 scrollTop 的赋值不做 clamp，便于断言）。
function makeScrollable() {
  const el = document.createElement('div')
  let scrollHeight = 0
  let clientHeight = 500
  let scrollTop = 0
  Object.defineProperty(el, 'scrollHeight', {
    configurable: true,
    get: () => scrollHeight,
  })
  Object.defineProperty(el, 'clientHeight', {
    configurable: true,
    get: () => clientHeight,
  })
  Object.defineProperty(el, 'scrollTop', {
    configurable: true,
    get: () => scrollTop,
    set: (v: number) => {
      scrollTop = v
    },
  })
  return {
    el,
    setScrollHeight: (h: number) => {
      scrollHeight = h
    },
  }
}

describe('useAutoScroll.scrollToBottom', () => {
  it('将 scrollTop 设为 scrollHeight', () => {
    const { scrollContainer, scrollToBottom } = useAutoScroll([])
    const { el, setScrollHeight } = makeScrollable()
    setScrollHeight(1000)
    scrollContainer.value = el

    scrollToBottom()

    expect(el.scrollTop).toBe(1000)
  })

  it('虚拟测量使 scrollHeight 增长时通过 rAF 重试直到稳定到底', () => {
    const { scrollContainer, scrollToBottom } = useAutoScroll([])
    const { el, setScrollHeight } = makeScrollable()
    setScrollHeight(1000)
    scrollContainer.value = el

    scrollToBottom()
    // 第一帧：已滚到底，但 scrollHeight 尚未稳定（首次记录）→ 继续调度
    expect(el.scrollTop).toBe(1000)
    expect(rafCallbacks).toHaveLength(1)

    // 测量完成：scrollHeight 增长，scrollTop 停留在旧值（未到底）
    setScrollHeight(2000)
    flushRaf()
    expect(el.scrollTop).toBe(2000)
    expect(rafCallbacks).toHaveLength(1)

    // scrollHeight 稳定且到底 → 停止
    flushRaf()
    expect(rafCallbacks).toHaveLength(0)
  })

  it('scrollHeight 持续变化时最多重试 5 次后停止', () => {
    const { scrollContainer, scrollToBottom } = useAutoScroll([])
    const { el, setScrollHeight } = makeScrollable()
    setScrollHeight(1000)
    scrollContainer.value = el

    scrollToBottom()
    let frames = 0
    while (rafCallbacks.length > 0) {
      setScrollHeight(1000 + ++frames * 100)
      flushRaf()
    }
    expect(frames).toBe(4)
    expect(el.scrollTop).toBe(1400)
  })

  it('用户手动上滚后不再强制拉回底部', () => {
    const { scrollContainer, scrollToBottom, onScroll } = useAutoScroll([])
    const { el, setScrollHeight } = makeScrollable()
    setScrollHeight(2000)
    el.scrollTop = 100 // 用户停在会话中间
    scrollContainer.value = el

    onScroll() // 记录用户已离开底部
    scrollToBottom()

    expect(el.scrollTop).toBe(100)
    expect(rafCallbacks).toHaveLength(0)
  })

  it('无容器时 no-op', () => {
    const { scrollToBottom } = useAutoScroll([])
    expect(() => scrollToBottom()).not.toThrow()
    expect(rafCallbacks).toHaveLength(0)
  })
})
