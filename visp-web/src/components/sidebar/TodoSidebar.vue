<script setup lang="ts">
import { ref, watch } from 'vue'
import { getApiBase } from '../../api/config'
import { renderMarkdown } from '../../utils/markdown'

const props = defineProps<{ sessionId: string | null }>()

// 依次尝试的 TODO.md 位置（相对项目根）
const TODO_PATHS = ['TODO.md', 'docs/todo/TODO.md', 'docs/TODO.md']

const html = ref('')
const loading = ref(false)
const error = ref('')
const notFound = ref(false)

async function load() {
  html.value = ''
  error.value = ''
  notFound.value = false
  if (!props.sessionId) return
  loading.value = true
  try {
    for (const path of TODO_PATHS) {
      const url = `${getApiBase()}/sessions/${props.sessionId}/preview/${encodeURIComponent(path)}`
      const res = await fetch(url)
      if (res.ok) {
        html.value = renderMarkdown(await res.text())
        return
      }
      // 404 继续尝试下一个路径，其余错误直接抛出
      if (res.status !== 404) {
        throw new Error(`HTTP ${res.status}`)
      }
    }
    notFound.value = true
  } catch (e) {
    error.value = String(e)
  } finally {
    loading.value = false
  }
}

// 会话变化时重新加载新项目的 TODO
watch(() => props.sessionId, load, { immediate: true })
</script>

<template>
  <div class="flex h-full flex-col">
    <!-- Header -->
    <div class="border-b border-gray-700 px-4 py-3">
      <h1 class="text-sm font-semibold text-gray-100">TODO</h1>
    </div>

    <!-- Empty state: no session selected -->
    <div v-if="!sessionId" class="flex-1 px-2 py-8 text-center text-sm text-gray-500">
      请先选择一个会话
    </div>

    <template v-else>
      <div v-if="loading" class="px-2 py-4 text-center text-sm text-gray-500">Loading…</div>
      <div v-else-if="error" class="px-2 py-4 text-center text-sm text-red-400">{{ error }}</div>
      <div v-else-if="notFound" class="flex-1 px-2 py-8 text-center text-sm text-gray-500">
        项目内未找到 TODO.md
      </div>
      <div
        v-else-if="html"
        class="markdown-body min-h-0 flex-1 overflow-y-auto px-3 py-3 text-sm text-gray-200"
        v-html="html"
      />
    </template>
  </div>
</template>
