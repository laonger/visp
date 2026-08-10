<script setup lang="ts">
import { computed, ref, watch, nextTick } from 'vue'
import { useChatStore } from '../../stores/chat'
import type { Message } from '../../stores/chat'

const props = defineProps<{ msg: Message }>()
const store = useChatStore()

const expanded = ref(true)
const contentRef = ref<HTMLDivElement | null>(null)

// Show streaming cursor only on the last thinking message while generating
const isStreaming = computed(() => {
  if (!store.generating) return false
  const messages = store.messages
  const lastIdx = messages.length - 1
  for (let i = lastIdx; i >= 0; i--) {
    if (messages[i].type === 'thinking') {
      return messages[i].id === props.msg.id
    }
    if (messages[i].type !== 'status') break
  }
  return false
})

// Auto-scroll inner content to bottom when content grows
watch(() => props.msg.content, async () => {
  if (!expanded.value) return
  await nextTick()
  const el = contentRef.value
  if (el) el.scrollTop = el.scrollHeight
})
</script>

<template>
  <div>
    <div class="flex px-5 py-1">
      <button
        class="group flex items-center gap-2 text-xs text-gray-500 transition-colors hover:text-gray-300"
        type="button"
        @click="expanded = !expanded"
      >
        <span class="w-3 shrink-0 text-center text-[10px] text-gray-600">
          {{ expanded ? '▾' : '▸' }}
        </span>
        <span
          class="inline-block h-2 w-2 shrink-0 rounded-full bg-gray-600 transition-colors group-hover:bg-gray-400"
          aria-hidden="true"
        />
        <span class="font-medium">Thinking</span>
      </button>
    </div>
    <div v-if="expanded" class="px-9 pb-2">
      <div
        ref="contentRef"
        class="max-h-72 overflow-y-auto whitespace-pre-wrap break-words rounded-lg bg-gray-800/60 px-3 py-2 text-xs leading-relaxed text-gray-500"
      >{{ msg.content }}<span v-if="isStreaming" class="thinking-cursor" aria-hidden="true" /></div>
    </div>
  </div>
</template>

<style scoped>
.thinking-cursor {
  display: inline-block;
  width: 0.5rem;
  height: 1em;
  margin-left: 0.125rem;
  vertical-align: text-bottom;
  border-radius: 1px;
  background-color: #9ca3af;
  animation: visp-blink 1s steps(2, start) infinite;
}

@keyframes visp-blink {
  to {
    visibility: hidden;
  }
}
</style>
