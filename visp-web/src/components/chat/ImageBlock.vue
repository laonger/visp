<script setup lang="ts">
import { computed } from 'vue'
import { useChatStore } from '../../stores/chat'
import type { Message } from '../../stores/chat'
import { getApiBase } from '../../api/config'

const props = defineProps<{ msg: Message }>()
defineEmits<{ loaded: [] }>()

const store = useChatStore()

// Build the image src URL:
// - If remote_url is present, use it directly (already a full URL)
// - If path is present, extract filename and serve via /api/sessions/:id/images/:filename
const imageSrc = computed<string | null>(() => {
  if (props.msg.imageRemoteUrl) {
    return props.msg.imageRemoteUrl
  }
  if (!props.msg.imagePath) return null

  // Extract filename from path (e.g. /project/.visp/images/foo.png -> foo.png)
  const parts = props.msg.imagePath.replace(/\\/g, '/').split('/')
  const filename = parts[parts.length - 1]
  if (!filename) return null

  const sessionId = store.currentSessionId
  if (!sessionId) return null

  return `${getApiBase()}/sessions/${sessionId}/images/${encodeURIComponent(filename)}`
})

// Alt text: filename from path or URL (matching CLI's alt_text extraction)
const altText = computed(() => {
  const source = props.msg.imagePath || props.msg.imageRemoteUrl || ''
  const parts = source.replace(/\\/g, '/').split('/')
  return parts[parts.length - 1] || 'image'
})

// Display path (for the 📁 address line, matching CLI render_image_block)
const displayPath = computed(() => props.msg.imagePath || '')
const displayUrl = computed(() => props.msg.imageRemoteUrl || '')
const isFromUser = computed(() => props.msg.fromUser === true)
</script>

<template>
  <div class="image-block flex px-4 py-2" :class="isFromUser ? 'justify-end' : 'justify-start'">
    <div class="max-w-[85%]">
      <!-- Image (CLI: ratatui_image::Image widget) -->
      <img
        v-if="imageSrc"
        :src="imageSrc"
        :alt="altText"
        class="max-w-full rounded-lg border shadow-lg"
        :class="isFromUser ? 'border-blue-400/30' : 'border-gray-700'"
        @load="$emit('loaded')"
      />

      <!-- Loading placeholder (CLI: [加载中: alt_text]) -->
      <div
        v-else
        class="flex items-center gap-2 rounded-lg bg-gray-800 px-4 py-3 text-sm text-gray-500"
      >
        <span>⏳</span>
        <span>[加载中: {{ altText }}]</span>
      </div>

      <!-- Address lines (CLI: 🔗 url / 📁 path, DarkGray) -->
      <div class="mt-1 space-y-0.5">
        <p v-if="displayUrl" class="truncate text-xs text-gray-500">
          🔗 {{ displayUrl }}
        </p>
        <p v-if="displayPath" class="truncate text-xs text-gray-500">
          📁 {{ displayPath }}
        </p>
      </div>
    </div>
  </div>
</template>
