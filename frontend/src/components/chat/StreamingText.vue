<script setup lang="ts">
import { computed } from 'vue'
import { handleCodeCopyClick, renderMarkdown } from '../../utils/markdown'

const props = defineProps<{
  text: string
  agentName?: string
}>()

const html = computed(() => renderMarkdown(props.text))
</script>

<template>
  <div class="flex justify-start px-4 py-2">
    <div
      class="max-w-[85%] rounded-2xl rounded-bl-sm bg-gray-800 px-4 py-2 text-sm leading-relaxed text-gray-100 shadow"
    >
      <div v-if="agentName" class="mb-1 text-xs font-semibold text-blue-400">
        {{ agentName }}
      </div>
      <div class="markdown-body" v-html="html" @click="handleCodeCopyClick" />
      <span class="streaming-cursor" aria-hidden="true" />
    </div>
  </div>
</template>

<style scoped>
.streaming-cursor {
  display: inline-block;
  width: 0.5rem;
  height: 1em;
  margin-left: 0.125rem;
  vertical-align: text-bottom;
  border-radius: 1px;
  background-color: #60a5fa;
  animation: visp-blink 1s steps(2, start) infinite;
}

@keyframes visp-blink {
  to {
    visibility: hidden;
  }
}
</style>
