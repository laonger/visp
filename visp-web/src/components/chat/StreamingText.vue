<script setup lang="ts">
import { computed, ref, watch, onBeforeUnmount } from 'vue'
import { handleCodeCopyClick, renderMarkdown } from '../../utils/markdown'

const props = defineProps<{
  text: string
  agentName?: string
}>()

// ── Streaming render throttling ──────────────────────────────────────
// While streaming, every text_delta re-renders this component and triggers
// a FULL markdown parse + syntax highlight of the accumulated text. For long
// output (e.g. generated game code) this can saturate the JS main thread,
// freezing the UI so the Stop button becomes unresponsive.
//
// Solution: leading-edge throttle — render the first delta immediately,
// then at most once per RENDER_INTERVAL. A trailing flush guarantees the
// final text is always rendered after the stream pauses.
const RENDER_INTERVAL = 100 // ms
const renderedText = ref(props.text)
let timer: ReturnType<typeof setTimeout> | null = null
let pendingText: string | null = null

watch(
  () => props.text,
  (t) => {
    if (timer !== null) {
      pendingText = t // remember latest for trailing flush
      return
    }
    renderedText.value = t
    timer = setTimeout(() => {
      timer = null
      if (pendingText !== null) {
        renderedText.value = pendingText
        pendingText = null
      }
    }, RENDER_INTERVAL)
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  if (timer !== null) clearTimeout(timer)
})

const html = computed(() => renderMarkdown(renderedText.value))
</script>

<template>
  <div class="flex justify-start px-4 py-2">
    <div
      class="max-w-[85%] rounded-2xl rounded-bl-sm bg-gray-800 px-4 py-2 text-sm leading-relaxed text-gray-100 shadow"
    >
      <div v-if="agentName" class="mb-1 text-xs font-semibold text-blue-400">
        {{ agentName }}
      </div>
      <div class="markdown-body" v-html="html" @click="handleCodeCopyClick" />
      <span class="streaming-cursor" aria-hidden="true" />
    </div>
  </div>
</template>

<style scoped>
.streaming-cursor {
  display: inline-block;
  width: 0.5rem;
  height: 1em;
  margin-left: 0.125rem;
  vertical-align: text-bottom;
  border-radius: 1px;
  background-color: #60a5fa;
  animation: visp-blink 1s steps(2, start) infinite;
}

@keyframes visp-blink {
  to {
    visibility: hidden;
  }
}
</style>
