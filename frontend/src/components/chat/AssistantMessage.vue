<script setup lang="ts">
import { computed } from 'vue'
import { handleCodeCopyClick, renderMarkdown } from '../../utils/markdown'
import type { Message } from '../../stores/chat'

const props = defineProps<{ msg: Message }>()

const html = computed(() => renderMarkdown(props.msg.content))
</script>

<template>
  <div class="flex justify-start px-4 py-2">
    <div
      class="max-w-[85%] rounded-2xl rounded-bl-sm bg-gray-800 px-4 py-2 text-sm leading-relaxed text-gray-100 shadow"
    >
      <div v-if="msg.agentName" class="mb-1 text-xs font-semibold text-blue-400">
        {{ msg.agentName }}
      </div>
      <div class="markdown-body" v-html="html" @click="handleCodeCopyClick" />
    </div>
  </div>
</template>
