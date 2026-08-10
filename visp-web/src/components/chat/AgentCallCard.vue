<script setup lang="ts">
import { computed, ref } from 'vue'
import { useChatStore } from '../../stores/chat'

const props = defineProps<{ subSessionId: string }>()

const store = useChatStore()
const expanded = ref(false)

const subagent = computed(() => store.subagents.get(props.subSessionId))

// Short session ID (first 8 chars), matching visp-cli's render_agent_call
const shortSid = computed(() => props.subSessionId.slice(0, 8))

function firstLine(text: string | null | undefined): string {
  if (!text) return ''
  const idx = text.indexOf('\n')
  return idx === -1 ? text : text.slice(0, idx)
}

// CLI: AgentStatus Running=Yellow, Done=Green, Error=Red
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
    class="ml-4 w-full max-w-[85%] cursor-pointer overflow-hidden rounded-lg border border-fuchsia-800/60 bg-gray-900/60"
    @click="expanded = !expanded"
  >
    <!-- Header: 🤖 agent_name: short_sid ... [show]  (AGENT_CALL_FG = Magenta) -->
    <div class="flex items-center justify-between px-3 py-2">
      <div class="flex items-center gap-2">
        <span aria-hidden="true" class="text-fuchsia-400">🤖</span>
        <span class="text-sm font-medium text-fuchsia-400">{{ subagent.agentName }}</span>
        <span class="text-xs text-fuchsia-400/60">{{ shortSid }}</span>
        <span
          data-status-icon
          class="text-xs font-bold"
          :class="statusConfig.colorClass"
        >{{ statusConfig.icon }}</span>
      </div>
      <button
        type="button"
        class="rounded px-2 py-1 text-xs font-medium text-fuchsia-400 transition-colors hover:bg-fuchsia-900/40"
        title="Show sub-agent messages"
        @click.stop="store.setActiveSubagent(props.subSessionId)"
      >
        [show]
      </button>
    </div>

    <div class="border-t border-fuchsia-800/40 px-3 py-2">
      <!-- Collapsed: first line of prompt (TOOL_RESULT_FG = DarkGray) -->
      <p v-if="!expanded" class="truncate text-xs text-gray-500">
        {{ firstLine(subagent.taskPrompt) }}
      </p>

      <!-- Expanded: full prompt (TOOL_RESULT_FG = DarkGray) -->
      <pre
        v-else
        class="overflow-x-auto whitespace-pre-wrap text-xs leading-relaxed text-gray-500"
      >{{ subagent.taskPrompt }}</pre>

      <!-- Result section -->
      <template v-if="(subagent.status === 'done' || subagent.status === 'error') && subagent.result">
        <!-- Collapsed: result summary "✓ first_line" (TOOL_RESULT_FG = DarkGray) -->
        <p
          v-if="!expanded"
          class="mt-1 truncate text-xs text-gray-500"
        >
          {{ subagent.status === 'error' ? '✗' : '✓' }} {{ firstLine(subagent.result) }}
        </p>

        <!-- Expanded: full result (ERROR_FG=Red on error, TOOL_RESULT_FG=DarkGray on success) -->
        <div v-else class="mt-2 border-t border-fuchsia-800/40 pt-2">
          <div class="mb-1 text-[10px] font-medium uppercase tracking-wider text-gray-600">
            Result
          </div>
          <pre
            class="max-h-72 overflow-y-auto whitespace-pre-wrap break-words text-xs leading-relaxed"
            :class="subagent.status === 'error' ? 'text-red-400' : 'text-gray-500'"
          >{{ subagent.result }}</pre>
        </div>
      </template>
    </div>
  </div>
</template>
