<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useRoute } from 'vue-router'
import { useChat } from '../../composables/useChat'

const route = useRoute()
const { store, sendMessage, sendCancel } = useChat()

const text = ref('')
const textareaEl = ref<HTMLTextAreaElement | null>(null)

const canSend = computed(() => text.value.trim().length > 0 && !store.generating)

function autoResize(): void {
  const el = textareaEl.value
  if (!el) return
  el.style.height = 'auto'
  el.style.height = `${el.scrollHeight}px`
}

function submit(): void {
  const content = text.value.trim()
  const sessionId = route.params.id
  if (!content || store.generating || typeof sessionId !== 'string') return
  sendMessage(content, sessionId)
  text.value = ''
  void nextTick(autoResize)
}

function onKeydown(event: KeyboardEvent): void {
  // Enter sends; Shift+Enter inserts a newline; ignore IME composition.
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault()
    submit()
  }
}
</script>

<template>
  <div class="flex items-end gap-2 px-4 pb-3">
    <textarea
      ref="textareaEl"
      v-model="text"
      rows="1"
      placeholder="Message visp… (Enter to send, Shift+Enter for newline)"
      class="max-h-40 min-h-10 flex-1 resize-none rounded-lg border border-gray-700 bg-gray-900 px-3 py-2 text-sm leading-relaxed text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
      @input="autoResize"
      @keydown="onKeydown"
    />
    <button
      v-if="store.generating"
      type="button"
      class="shrink-0 rounded-lg bg-red-600 px-4 py-2 text-sm font-medium text-white transition-colors hover:bg-red-500"
      @click="sendCancel()"
    >
      Stop
    </button>
    <button
      v-else
      type="button"
      :disabled="!canSend"
      class="shrink-0 rounded-lg px-4 py-2 text-sm font-medium transition-colors"
      :class="
        canSend
          ? 'bg-blue-600 text-white hover:bg-blue-500'
          : 'cursor-not-allowed bg-gray-700 text-gray-500'
      "
      @click="submit"
    >
      Send
    </button>
  </div>
</template>
