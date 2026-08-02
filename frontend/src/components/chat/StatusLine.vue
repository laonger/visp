<script setup lang="ts">
import type { Message } from '../../stores/chat'

defineProps<{ msg: Message }>()
</script>

<template>
  <div class="flex items-center gap-2 px-5 py-1">
    <span class="h-1 w-1 shrink-0 rounded-full bg-gray-600" aria-hidden="true" />
    <span class="truncate text-xs text-gray-500">{{ msg.content }}</span>
  </div>
</template>
