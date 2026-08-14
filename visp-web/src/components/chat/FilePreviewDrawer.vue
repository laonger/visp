<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { getApiBase } from '../../api/config'
import { renderMarkdown } from '../../utils/markdown'
import type { ProjectFileKind } from '../../api/types'

const props = defineProps<{
  open: boolean
  sessionId: string | null
  file: { path: string; name: string; kind: ProjectFileKind } | null
}>()

const emit = defineEmits<{
  (e: 'close'): void
}>()

const content = ref('')
const error = ref('')
const loading = ref(false)

const fileUrl = computed(() => {
  if (!props.sessionId || !props.file) return ''
  return `${getApiBase()}/sessions/${props.sessionId}/preview/${encodeURIComponent(props.file.path)}`
})

function isMarkdown(name: string): boolean {
  return /\.(md|markdown)$/i.test(name)
}

// Fetch text content whenever the file (or session) changes. Images are
// loaded directly via <img>, so no fetch needed for them.
watch(
  () => [props.file, props.sessionId] as const,
  async ([file, sessionId]) => {
    content.value = ''
    error.value = ''
    if (!file || !sessionId || file.kind !== 'text') return
    loading.value = true
    try {
      const url = `${getApiBase()}/sessions/${sessionId}/preview/${encodeURIComponent(file.path)}`
      const res = await fetch(url)
      if (!res.ok) throw new Error(`HTTP ${res.status}`)
      content.value = await res.text()
    } catch (e) {
      error.value = String(e)
    } finally {
      loading.value = false
    }
  },
  { immediate: true },
)

function close() {
  emit('close')
}
</script>

<template>
  <div
    v-if="open && file && sessionId"
    class="file-preview-drawer h-full w-3/5 shrink-0 border-l border-blue-800/60 bg-gray-900 shadow-xl transition-all duration-300"
  >
    <!-- Header -->
    <div class="flex items-center justify-between border-b border-blue-800/40 px-4 py-3">
      <span class="min-w-0 truncate text-sm font-semibold text-blue-400" :title="file.name">
        📄 {{ file.name }}
      </span>
      <button
        type="button"
        class="close-btn rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
        title="Close"
        @click="close"
      >
        ✕
      </button>
    </div>

    <!-- Content -->
    <div class="h-[calc(100%-3.5rem)] w-full overflow-auto">
      <img
        v-if="file.kind === 'image'"
        :src="fileUrl"
        :alt="file.name"
        class="mx-auto h-full w-full object-contain"
      />
      <div
        v-else-if="file.kind === 'text' && isMarkdown(file.name)"
        class="markdown-body px-4 py-3 text-sm text-gray-200"
        v-html="renderMarkdown(content)"
      />
      <pre
        v-else-if="file.kind === 'text'"
        class="preview-pre whitespace-pre-wrap px-4 py-3 text-sm text-gray-200"
      >{{ content }}</pre>
      <div v-else class="px-4 py-3 text-sm text-gray-500">该文件类型暂不支持预览</div>

      <div v-if="loading" class="px-4 py-3 text-sm text-gray-500">Loading…</div>
      <div v-if="error" class="preview-error px-4 py-3 text-sm text-red-400">{{ error }}</div>
    </div>
  </div>
</template>
