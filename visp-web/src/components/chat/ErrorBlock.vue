<script setup lang="ts">
import type { Message } from '../../stores/chat'

defineProps<{ msg: Message }>()
</script>

<template>
  <div class="flex justify-start px-4 py-2">
    <div
      class="w-full max-w-[85%] rounded-lg bg-red-900/50 px-3 py-2 text-sm leading-relaxed text-red-300 ring-1 ring-inset ring-red-800/60"
    >
      <span
        v-if="msg.code"
        class="mr-2 inline-block rounded bg-red-800/60 px-1.5 py-0.5 align-middle font-mono text-[10px] font-medium uppercase tracking-wide text-red-200"
      >
        {{ msg.code }}
      </span>
      <span class="whitespace-pre-wrap break-words">{{ msg.content }}</span>
    </div>
  </div>
</template>
