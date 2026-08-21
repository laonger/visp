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
      <span class="streaming-marquee" aria-hidden="true">
        <span class="streaming-marquee__track">
          <span class="streaming-marquee__slot">
            <span class="streaming-marquee__dot" />
            生成中 • Generating
          </span>
          <span class="streaming-marquee__slot">
            <span class="streaming-marquee__dot" />
            生成中 • Generating
          </span>
        </span>
      </span>
    </div>
  </div>
</template>

<style scoped>
.streaming-marquee {
  display: inline-flex;
  vertical-align: text-bottom;
  align-items: center;
  width: 6.5rem;
  max-width: 100%;
  overflow: hidden;
  margin-left: 0.25rem;
  color: #60a5fa;
  font-family: var(--mono);
  font-size: 0.75rem;
  line-height: 1;
  mask-image: linear-gradient(
    90deg,
    transparent 0%,
    black 12%,
    black 88%,
    transparent 100%
  );
  -webkit-mask-image: linear-gradient(
    90deg,
    transparent 0%,
    black 12%,
    black 88%,
    transparent 100%
  );
}

.streaming-marquee__track {
  display: inline-flex;
  white-space: nowrap;
  will-change: transform;
  animation: visp-marquee 4s linear infinite;
}

.streaming-marquee__slot {
  display: inline-flex;
  align-items: center;
  gap: 0.375rem;
  padding-right: 1.5rem;
  text-shadow: 0 0 10px rgba(96, 165, 250, 0.45);
}

.streaming-marquee__dot {
  width: 0.375rem;
  height: 0.375rem;
  border-radius: 9999px;
  background: #60a5fa;
  box-shadow: 0 0 8px #60a5fa;
  animation: visp-pulse 1.2s ease-in-out infinite;
}

@keyframes visp-marquee {
  0% {
    transform: translateX(0);
  }
  100% {
    transform: translateX(-50%);
  }
}

@keyframes visp-pulse {
  0%,
  100% {
    opacity: 0.45;
    transform: scale(0.9);
  }
  50% {
    opacity: 1;
    transform: scale(1.15);
  }
}

@media (prefers-reduced-motion: reduce) {
  .streaming-marquee__track,
  .streaming-marquee__dot {
    animation: none;
  }

  .streaming-marquee__dot {
    opacity: 1;
  }
}
</style>
