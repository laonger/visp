<script setup lang="ts">
import { computed, type Component } from 'vue'
import { useChatStore, type Message } from '../../stores/chat'
import ThinkingBlock from './ThinkingBlock.vue'
import ToolCallBlock from './ToolCallBlock.vue'
import AssistantMessage from './AssistantMessage.vue'
import StatusLine from './StatusLine.vue'
import ErrorBlock from './ErrorBlock.vue'
import ImageBlock from './ImageBlock.vue'
import StreamingText from './StreamingText.vue'
import UserQueryPanel from './UserQueryPanel.vue'

const store = useChatStore()

const subagent = computed(() => {
  if (!store.activeSubagentId) return null
  return store.subagents.get(store.activeSubagentId) ?? null
})

function componentFor(msg: Message): Component {
  switch (msg.type) {
    case 'assistant':
      return AssistantMessage
    case 'thinking':
      return ThinkingBlock
    case 'tool_call':
    case 'tool_result':
      return ToolCallBlock
    case 'status':
      return StatusLine
    case 'error':
      return ErrorBlock
    case 'image':
      return ImageBlock
    case 'user_query':
      return UserQueryPanel
    default:
      return 'div' as unknown as Component
  }
}

// CLI: AgentStatus Running=Yellow ▶, Done=Green ✓, Error=Red ✗
function statusSymbol(status: string): string {
  switch (status) {
    case 'running':
      return '▶'
    case 'done':
      return '✓'
    case 'error':
      return '✗'
    default:
      return '▶'
  }
}

function statusColorClass(status: string): string {
  switch (status) {
    case 'running':
      return 'text-yellow-400'
    case 'done':
      return 'text-green-400'
    case 'error':
      return 'text-red-400'
    default:
      return 'text-yellow-400'
  }
}
</script>

<template>
  <div
    v-if="subagent"
    class="subagent-drawer fixed right-0 top-0 z-40 h-full w-80 transform border-l border-fuchsia-800/60 bg-gray-900 shadow-xl transition-transform duration-300 sm:w-96"
  >
    <!-- Tab header: status symbol + agent name (CLI tab_label_line, AGENT_CALL_FG=Magenta) -->
    <div class="flex items-center justify-between border-b border-fuchsia-800/40 px-4 py-3">
      <div class="flex items-center gap-2">
        <span class="subagent-status text-sm font-medium" :class="statusColorClass(subagent.status)">{{ statusSymbol(subagent.status) }}</span>
        <span class="text-sm font-semibold text-fuchsia-400">{{ subagent.agentName }}</span>
      </div>
      <button
        type="button"
        class="subagent-close rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
        aria-label="Close"
        @click="store.setActiveSubagent(null)"
      >
        ✕
      </button>
    </div>

    <!-- Messages -->
    <div class="flex h-[calc(100%-7rem)] flex-col overflow-y-auto p-4">
      <!-- Task prompt (CLI sub tab: "📋 prompt", USER_FG=Cyan) -->
      <div v-if="subagent.taskPrompt" class="subagent-task-prompt mb-3 rounded bg-gray-800/50 px-3 py-2">
        <pre class="whitespace-pre-wrap text-xs leading-relaxed text-cyan-400">📋 {{ subagent.taskPrompt }}</pre>
      </div>

      <component
        :is="componentFor(msg)"
        v-for="msg in subagent.messages"
        :key="msg.id"
        :msg="msg"
      />

      <div v-if="subagent.streamingText" class="subagent-streaming">
        <StreamingText :text="subagent.streamingText" :agent-name="subagent.agentName" />
      </div>
    </div>

    <!-- Usage footer (TOOL_RESULT_FG=DarkGray) -->
    <div class="absolute bottom-0 left-0 right-0 border-t border-gray-700 bg-gray-900 px-4 py-2">
      <div class="subagent-usage flex items-center gap-3 text-xs text-gray-500">
        <span class="font-medium text-gray-400">Usage</span>
        <span>In: {{ subagent.usage.inputTokens }}</span>
        <span>Out: {{ subagent.usage.outputTokens }}</span>
        <span>Tools: {{ subagent.usage.toolCalls }}</span>
      </div>
    </div>
  </div>
</template>
