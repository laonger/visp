<script setup lang="ts">
import { ref } from 'vue'
import type { Message } from '../../stores/chat'

defineProps<{ msg: Message }>()

const expanded = ref(false)
</script>

<template>
  <div>
    <div class="flex px-5 py-1">
      <button
        class="group flex items-center gap-2 text-xs text-gray-500 transition-colors hover:text-gray-300"
        type="button"
        @click="expanded = !expanded"
      >
        <span class="w-3 shrink-0 text-center text-[10px] text-gray-600">
          {{ expanded ? '▾' : '▸' }}
        </span>
        <span
          class="inline-block h-2 w-2 shrink-0 rounded-full bg-gray-600 transition-colors group-hover:bg-gray-400"
          aria-hidden="true"
        />
        <span class="font-medium">Thinking</span>
      </button>
    </div>
    <div v-if="expanded" class="px-9 pb-2">
      <pre
        class="max-h-72 overflow-y-auto whitespace-pre-wrap break-words rounded-lg bg-gray-800/60 px-3 py-2 text-xs leading-relaxed text-gray-500"
      >{{ msg.content }}</pre>
    </div>
  </div>
</template>
