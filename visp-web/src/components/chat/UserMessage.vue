<script setup lang="ts">
import type { Message } from '../../stores/chat'

defineProps<{ msg: Message }>()
</script>

<template>
  <div class="flex justify-end px-4 py-2">
    <div
      class="max-w-[85%] whitespace-pre-wrap break-words rounded-2xl rounded-br-sm bg-blue-600 px-4 py-2 text-sm leading-relaxed text-white shadow"
    >
      {{ msg.content }}
    </div>
  </div>
</template>
