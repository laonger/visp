<script setup lang="ts">
import { computed, ref } from 'vue'
import { useChatStore, type Message } from '../../stores/chat'

const props = defineProps<{ msg: Message }>()

const store = useChatStore()
const expanded = ref(false)

const toolState = computed(() =>
  props.msg.callId ? store.toolCalls.get(props.msg.callId) : undefined,
)
const hasResult = computed(() => Boolean(toolState.value?.result))
const isError = computed(() => Boolean(toolState.value?.isError))

// Pretty-print JSON arguments when possible, fall back to raw text.
const argsText = computed(() => {
  try {
    return JSON.stringify(JSON.parse(props.msg.content), null, 2)
  } catch {
    return props.msg.content
  }
})
</script>

<template>
  <div class="flex justify-start px-4 py-1.5">
    <div
      class="w-full max-w-[85%] overflow-hidden rounded-lg border border-gray-700 bg-gray-800"
      :class="isError ? 'border-red-700/60' : ''"
    >
      <button
        class="flex w-full items-center gap-2 px-3 py-2 text-left transition-colors hover:bg-gray-700/50"
        type="button"
        @click="expanded = !expanded"
      >
        <span class="w-4 shrink-0 text-center text-xs text-gray-500">
          {{ expanded ? '▾' : '▸' }}
        </span>
        <span class="flex-1 truncate text-xs font-medium text-gray-200">
          <span class="mr-1.5" aria-hidden="true">⚙</span>
          {{ toolState?.toolName ?? msg.toolName }}
        </span>
        <span v-if="isError" class="shrink-0 text-xs font-medium text-red-400">failed</span>
        <span v-else-if="hasResult" class="shrink-0 text-xs font-medium text-green-400">done</span>
        <span
          v-else
          class="inline-block h-3 w-3 shrink-0 animate-spin rounded-full border-2 border-gray-600 border-t-blue-400"
          role="status"
          aria-label="running"
        />
      </button>

      <div v-if="expanded" class="border-t border-gray-700 px-3 py-2">
        <pre class="overflow-x-auto text-xs leading-relaxed text-gray-300">{{ argsText }}</pre>
        <div v-if="hasResult" class="mt-2 border-t border-gray-700 pt-2">
          <div class="mb-1 text-[10px] font-medium uppercase tracking-wider text-gray-500">
            Result
          </div>
          <pre
            class="max-h-72 overflow-y-auto whitespace-pre-wrap break-words text-xs leading-relaxed"
            :class="isError ? 'text-red-300' : 'text-gray-300'"
          >{{ toolState?.result }}</pre>
        </div>
      </div>
    </div>
  </div>
</template>
