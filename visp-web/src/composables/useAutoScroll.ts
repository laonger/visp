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
    if (el) el.scrollTop = el.scrollHeight
  }

  const sourceList = (Array.isArray(sources) ? sources : [sources]) as readonly WatchSource[]

  watch(sourceList, async () => {
    if (!stickToBottom.value) return
    await nextTick()
    scrollToBottom()
  })

  return { scrollContainer, scrollToBottom, onScroll }
}
