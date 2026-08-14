<script setup lang="ts">
import { ref, watch } from 'vue'
import { fetchProjectFiles } from '../../api/client'
import type { ProjectFileEntry, ProjectFileKind } from '../../api/types'
import { useFileBrowserStore } from '../../stores/fileBrowser'

const props = defineProps<{ sessionId: string | null }>()
const emit = defineEmits<{
  (e: 'preview', file: { path: string; name: string; kind: ProjectFileKind }): void
}>()

const fileBrowserStore = useFileBrowserStore()

const currentPath = ref('')
const parentPath = ref('')
const entries = ref<ProjectFileEntry[]>([])
const loading = ref(false)
const error = ref('')
const unsupported = ref('')

async function loadDir(relPath?: string) {
  if (!props.sessionId) return
  loading.value = true
  error.value = ''
  try {
    const result = await fetchProjectFiles(props.sessionId, relPath)
    currentPath.value = result.current
    parentPath.value = result.parent
    entries.value = result.entries
  } catch (e) {
    error.value = String(e)
    entries.value = []
  } finally {
    loading.value = false
  }
}

// Reset to the project root whenever the session changes
watch(
  () => props.sessionId,
  (id) => {
    currentPath.value = ''
    parentPath.value = ''
    entries.value = []
    unsupported.value = ''
    if (id) {
      void loadDir()
    }
  },
  { immediate: true },
)

// 文件链接点击（openPath）设置的定位目标：加载对应目录并消费
watch(
  () => fileBrowserStore.pendingDir,
  (dir) => {
    if (!dir) return
    if (props.sessionId) {
      void loadDir(dir)
    }
    fileBrowserStore.clearPendingDir()
  },
)

function onEntryClick(entry: ProjectFileEntry) {
  if (entry.kind === 'dir') {
    unsupported.value = ''
    void loadDir(entry.path)
  } else if (entry.kind === 'text' || entry.kind === 'image') {
    unsupported.value = ''
    emit('preview', { path: entry.path, name: entry.name, kind: entry.kind })
  } else {
    unsupported.value = `「${entry.name}」暂不支持预览`
  }
}

function goUp() {
  if (parentPath.value) {
    void loadDir(parentPath.value)
  }
}

const kindIcon: Record<ProjectFileKind, string> = {
  dir: '📁',
  text: '📄',
  image: '🖼',
  other: '❓',
}
</script>

<template>
  <div class="flex h-full flex-col">
    <!-- Header -->
    <div class="border-b border-gray-700 px-4 py-3">
      <h1 class="text-sm font-semibold text-gray-100">项目文件</h1>
      <div class="mt-0.5 truncate text-xs text-gray-500" :title="currentPath">
        {{ currentPath || '（根目录）' }}
      </div>
    </div>

    <!-- Empty state: no session selected -->
    <div v-if="!sessionId" class="flex-1 px-2 py-8 text-center text-sm text-gray-500">
      请先选择一个会话
    </div>

    <template v-else>
      <!-- Path bar -->
      <div class="flex items-center gap-2 border-b border-gray-700 px-4 py-2">
        <button
          v-if="parentPath"
          class="up-btn rounded border border-gray-600 px-2 py-0.5 text-xs text-gray-300 hover:bg-gray-700"
          @click="goUp"
        >
          ↑ 上级
        </button>
        <span v-else class="text-xs text-gray-600">根目录</span>
      </div>

      <!-- Entries -->
      <div class="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        <div v-if="loading" class="px-2 py-4 text-center text-sm text-gray-500">Loading…</div>
        <div v-else-if="error" class="px-2 py-4 text-center text-sm text-red-400">{{ error }}</div>
        <div v-else-if="entries.length === 0" class="px-2 py-4 text-center text-sm text-gray-500">
          空目录
        </div>
        <template v-else>
          <button
            v-for="entry in entries"
            :key="entry.path"
            class="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm text-gray-300 hover:bg-gray-700"
            :class="entry.kind === 'dir' ? 'file-entry-dir' : 'file-entry-file'"
            @click="onEntryClick(entry)"
          >
            <span class="w-5 shrink-0 text-center">{{ kindIcon[entry.kind] }}</span>
            <span class="min-w-0 flex-1 truncate">{{ entry.name }}</span>
          </button>
          <div v-if="unsupported" class="mt-1 px-2 text-xs text-gray-500">{{ unsupported }}</div>
        </template>
      </div>
    </template>
  </div>
</template>
