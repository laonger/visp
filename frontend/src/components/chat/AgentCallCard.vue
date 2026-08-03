<script setup lang="ts">
import { computed, ref } from 'vue'
import { useChatStore } from '../../stores/chat'

const props = defineProps<{ subSessionId: string }>()

const store = useChatStore()
const expanded = ref(false)

const subagent = computed(() => store.subagents.get(props.subSessionId))

function firstLine(text: string | null | undefined): string {
  if (!text) return ''
  const idx = text.indexOf('\n')
  return idx === -1 ? text : text.slice(0, idx)
}

const statusConfig = computed(() => {
  switch (subagent.value?.status) {
    case 'running':
      return { icon: '▶', colorClass: 'text-yellow-400' }
    case 'done':
      return { icon: '✓', colorClass: 'text-green-400' }
    case 'error':
      return { icon: '✗', colorClass: 'text-red-400' }
    default:
      return { icon: '▶', colorClass: 'text-yellow-400' }
  }
})
</script>

<template>
  <div
    v-if="subagent"
    class="ml-4 w-full max-w-[85%] cursor-pointer overflow-hidden rounded-lg border border-purple-800 bg-purple-950/40"
    @click="expanded = !expanded"
  >
    <div class="flex items-center justify-between px-3 py-2">
      <div class="flex items-center gap-2">
        <span aria-hidden="true">🤖</span>
        <span class="text-sm font-medium text-purple-100">{{ subagent.agentName }}</span>
        <span
          data-status-icon
          class="text-xs font-bold"
          :class="statusConfig.colorClass"
        >{{ statusConfig.icon }}</span>
      </div>
      <button
        type="button"
        class="rounded px-2 py-1 text-xs font-medium text-purple-200 transition-colors hover:bg-purple-900/60"
        @click.stop="store.setActiveSubagent(props.subSessionId)"
      >
        查看详情
      </button>
    </div>

    <div class="border-t border-purple-800/60 px-3 py-2">
      <pre
        v-if="expanded"
        class="overflow-x-auto whitespace-pre-wrap text-xs leading-relaxed text-purple-200"
      >{{ subagent.taskPrompt }}</pre>
      <p v-else class="truncate text-xs text-purple-200">
        {{ firstLine(subagent.taskPrompt) }}
      </p>

      <template v-if="(subagent.status === 'done' || subagent.status === 'error') && subagent.result">
        <div v-if="expanded" class="mt-2 border-t border-purple-800/60 pt-2">
          <div class="mb-1 text-[10px] font-medium uppercase tracking-wider text-purple-400">
            Result
          </div>
          <pre
            class="max-h-72 overflow-y-auto whitespace-pre-wrap break-words text-xs leading-relaxed"
            :class="subagent.status === 'error' ? 'text-red-300' : 'text-purple-200'"
          >{{ subagent.result }}</pre>
        </div>
        <p
          v-else
          class="mt-1 truncate text-xs"
          :class="subagent.status === 'error' ? 'text-red-300' : 'text-purple-200'"
        >
          {{ firstLine(subagent.result) }}
        </p>
      </template>
    </div>
  </div>
</template>
