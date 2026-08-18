<script setup lang="ts">
import { ref, watch, onBeforeUnmount } from 'vue'
import { getApiBase } from '../../api/config'
import { renderMarkdown } from '../../utils/markdown'
import { fetchProjectFiles } from '../../api/client'

const props = defineProps<{ sessionId: string | null }>()

const html = ref('')
const loading = ref(false)
const error = ref('')
const notFound = ref(false)

let watchWs: WebSocket | null = null
let reloadTimer: ReturnType<typeof setTimeout> | null = null

function watchUrl(): string {
  const wsBase = getApiBase().replace(/^http/, 'ws')
  return `${wsBase}/sessions/${props.sessionId}/preview/watch`
}

/// 用 files 端点逐层列目录探测 TODO.md 位置（只请求存在的路径，全程 200，
/// 不产生 404 资源加载错误）；找不到返回 null。
async function findTodoPath(): Promise<string | null> {
  const root = await fetchProjectFiles(props.sessionId!)
  if (root.entries.some((e) => e.name === 'TODO.md')) return 'TODO.md'

  const docs = root.entries.find((e) => e.name === 'docs' && e.kind === 'dir')
  if (docs) {
    const docsList = await fetchProjectFiles(props.sessionId!, 'docs')
    if (docsList.entries.some((e) => e.name === 'TODO.md')) return 'docs/TODO.md'

    const todo = docsList.entries.find((e) => e.name === 'todo' && e.kind === 'dir')
    if (todo) {
      const todoList = await fetchProjectFiles(props.sessionId!, 'docs/todo')
      if (todoList.entries.some((e) => e.name === 'TODO.md')) return 'docs/todo/TODO.md'
    }
  }
  return null
}

async function load() {
  html.value = ''
  error.value = ''
  notFound.value = false
  if (!props.sessionId) return
  loading.value = true
  try {
    const path = await findTodoPath()
    if (!path) {
      // 项目内没有 TODO.md → 不渲染 TODO 面板内容，也不发任何 404 请求
      notFound.value = true
      return
    }
    const url = `${getApiBase()}/sessions/${props.sessionId}/preview/${encodeURIComponent(path)}`
    const res = await fetch(url)
    if (!res.ok) throw new Error(`HTTP ${res.status}`)
    html.value = renderMarkdown(await res.text())
  } catch (e) {
    error.value = String(e)
  } finally {
    loading.value = false
  }
}

function connectWatcher() {
  disconnectWatcher()
  if (!props.sessionId) return

  watchWs = new WebSocket(watchUrl())

  watchWs.onmessage = () => {
    // Debounce reloads: 连续文件变化时只在最后一次变化后重新加载
    if (reloadTimer) clearTimeout(reloadTimer)
    reloadTimer = setTimeout(() => {
      load()
    }, 300)
  }

  watchWs.onerror = () => {
    // 静默处理——watcher 会自动断开，用户仍可切换会话触发重连
  }
}

function disconnectWatcher() {
  if (reloadTimer) {
    clearTimeout(reloadTimer)
    reloadTimer = null
  }
  if (watchWs) {
    watchWs.close()
    watchWs = null
  }
}

// 会话变化时加载新项目的 TODO，并连接 watch 实时刷新
watch(
  () => props.sessionId,
  () => {
    load()
    connectWatcher()
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  disconnectWatcher()
})
</script>

<template>
  <!-- 项目内没有 TODO.md 时不渲染任何内容（无 404 加载，无占位提示） -->
  <div v-if="!notFound" class="flex h-full flex-col">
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
      <div
        v-else-if="html"
        class="todo-markdown markdown-body min-h-0 flex-1 overflow-y-auto px-3 py-3 text-sm text-gray-200"
        v-html="html"
      />
    </template>
  </div>
</template>

<style scoped>
/* 侧边栏仅 256px 宽，覆盖全局 .markdown-body 的标题字号（对话区不受影响） */
.todo-markdown :deep(h1) {
  font-size: 0.95rem;
  margin: 0.5rem 0 0.25rem;
}
.todo-markdown :deep(h2) {
  font-size: 0.9rem;
  margin: 0.5rem 0 0.25rem;
}
.todo-markdown :deep(h3) {
  font-size: 0.85rem;
  margin: 0.5rem 0 0.25rem;
}
.todo-markdown :deep(h4) {
  font-size: 0.85rem;
  margin: 0.5rem 0 0.25rem;
}
</style>
