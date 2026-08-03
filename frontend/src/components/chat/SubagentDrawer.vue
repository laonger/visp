<script setup lang="ts">
import { computed, type Component } from 'vue'
import { useChatStore, type Message } from '../../stores/chat'
import ThinkingBlock from './ThinkingBlock.vue'
import ToolCallBlock from './ToolCallBlock.vue'
import AssistantMessage from './AssistantMessage.vue'
import StreamingText from './StreamingText.vue'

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
    default:
      return 'div' as unknown as Component
  }
}

function statusSymbol(status: string): string {
  switch (status) {
    case 'running':
      return '▶'
    case 'done':
      return '✓'
    case 'error':
      return '✗'
    default:
      return '◆'
  }
}
</script>

<template>
  <div
    v-if="subagent"
    class="subagent-drawer fixed right-0 top-0 z-40 h-full w-80 transform border-l border-gray-700 bg-gray-900 shadow-xl transition-transform duration-300 sm:w-96"
  >
    <!-- Header -->
    <div class="flex items-center justify-between border-b border-gray-700 px-4 py-3">
      <div class="flex items-center gap-2">
        <span class="subagent-status text-sm font-medium text-yellow-400">{{ statusSymbol(subagent.status) }}</span>
        <span class="text-sm font-semibold text-gray-100">{{ subagent.agentName }}</span>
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

    <!-- Usage footer -->
    <div class="absolute bottom-0 left-0 right-0 border-t border-gray-700 bg-gray-900 px-4 py-2">
      <div class="subagent-usage flex items-center gap-3 text-xs text-gray-400">
        <span class="font-medium text-gray-300">Usage</span>
        <span>In: {{ subagent.usage.inputTokens }}</span>
        <span>Out: {{ subagent.usage.outputTokens }}</span>
        <span>Tools: {{ subagent.usage.toolCalls }}</span>
      </div>
    </div>
  </div>
</template>
