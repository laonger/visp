<script setup lang="ts">
import { useChatStore } from '../../stores/chat'

// Optional msg prop keeps the component usable both as a timeline row
// (type 'usage') and as a standalone badge in the composer bar.
defineProps<{ msg?: unknown }>()

const store = useChatStore()
</script>

<template>
  <div
    v-if="store.usage.inputTokens || store.usage.outputTokens"
    class="inline-flex items-center gap-1.5 rounded-full bg-gray-700 px-2.5 py-0.5 text-[10px] font-medium text-gray-400"
  >
    <span>in {{ store.usage.inputTokens.toLocaleString() }}</span>
    <span class="text-gray-600">·</span>
    <span>out {{ store.usage.outputTokens.toLocaleString() }}</span>
  </div>
</template>
