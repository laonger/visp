import { nextTick, ref, watch, type WatchSource } from 'vue'

/**
 * Auto-scroll composable for the chat timeline.
 *
 * - `scrollContainer` is a template ref to attach to the scrollable element.
 * - `scrollToBottom()` scrolls the container to the bottom (no-op before mount).
 * - `onScroll()` should be bound to the container's scroll event; it tracks
 *   whether the user is near the bottom so we don't yank them up the history.
 * - Watches the given sources (message list, streaming text, ...) and scrolls
 *   to the bottom when the user was already near the bottom.
 */

// 虚拟列表（vue-virtual）的行测量是异步的（ResizeObserver）：滚动到底后
// scrollHeight 仍会随测量持续增长。scrollToBottom 在数帧内反复追滚，直到
// scrollHeight 稳定且已到底，避免恢复会话时停在会话中段。
const MAX_SCROLL_RETRIES = 5
const BOTTOM_THRESHOLD = 40

export function useAutoScroll(sources: WatchSource | readonly WatchSource[]) {
  const scrollContainer = ref<HTMLElement | null>(null)
  const stickToBottom = ref(true)

  function isNearBottom(): boolean {
    const el = scrollContainer.value
    if (!el) return true
    return el.scrollHeight - el.scrollTop - el.clientHeight < 120
  }

  function onScroll(): void {
    stickToBottom.value = isNearBottom()
  }

  function scrollToBottom(): void {
    const el = scrollContainer.value
    if (!el) return
    let attempts = 0
    let prevScrollHeight = -1
    const retry = () => {
      // 用户手动上滚后不再强制拉回底部
      if (!stickToBottom.value) return
      attempts++
      el.scrollTop = el.scrollHeight
      const stable = el.scrollHeight === prevScrollHeight
      const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < BOTTOM_THRESHOLD
      prevScrollHeight = el.scrollHeight
      if (attempts >= MAX_SCROLL_RETRIES || (stable && atBottom)) return
      requestAnimationFrame(retry)
    }
    retry()
  }

  const sourceList = (Array.isArray(sources) ? sources : [sources]) as readonly WatchSource[]

  watch(sourceList, async () => {
    if (!stickToBottom.value) return
    await nextTick()
    scrollToBottom()
  })

  return { scrollContainer, scrollToBottom, onScroll, stickToBottom }
}
