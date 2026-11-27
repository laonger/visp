<script setup lang="ts">
import { ref, watch, onMounted } from 'vue'
import { browseDirs, type DirEntry } from '../api/client'

const props = defineProps<{ show: boolean }>()
const emit = defineEmits<{
  (e: 'select', path: string): void
  (e: 'close'): void
}>()

const currentPath = ref('')
const parentPath = ref<string | null>(null)
const entries = ref<DirEntry[]>([])
const loading = ref(false)
const error = ref('')

async function loadDir(path?: string) {
  loading.value = true
  error.value = ''
  try {
    const result = await browseDirs(path)
    currentPath.value = result.current
    parentPath.value = result.parent
    entries.value = result.entries
  } catch (e) {
    error.value = String(e)
  } finally {
    loading.value = false
  }
}

function selectDir(path: string) {
  emit('select', path)
}

function navigateTo(path: string) {
  loadDir(path)
}

function goUp() {
  if (parentPath.value) {
    loadDir(parentPath.value)
  }
}

function confirm() {
  if (currentPath.value) {
    emit('select', currentPath.value)
  }
}

onMounted(() => {
  loadDir()
})

watch(() => props.show, (show) => {
  if (show) {
    loadDir()
  }
})
</script>

<template>
  <div v-if="show" class="fixed inset-0 z-50 flex items-center justify-center bg-black/60" @click.self="emit('close')">
    <div class="flex max-h-[70vh] w-[32rem] flex-col rounded-lg border border-gray-700 bg-gray-800 shadow-xl">
      <!-- Header -->
      <div class="flex items-center justify-between border-b border-gray-700 px-4 py-3">
        <h2 class="text-sm font-semibold text-gray-100">Select Project Directory</h2>
        <button class="text-gray-400 hover:text-gray-200" @click="emit('close')">
          <svg class="h-5 w-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
          </svg>
        </button>
      </div>

      <!-- Current path + up button -->
      <div class="flex items-center gap-2 border-b border-gray-700 px-4 py-2">
        <button
          class="rounded px-2 py-1 text-sm text-gray-400 hover:bg-gray-700 hover:text-gray-200 disabled:opacity-30"
          :disabled="!parentPath"
          @click="goUp"
        >
          ↑
        </button>
        <span class="truncate text-xs text-gray-400">{{ currentPath }}</span>
      </div>

      <!-- Directory list -->
      <div class="flex-1 overflow-y-auto px-2 py-1">
        <div v-if="loading" class="py-8 text-center text-sm text-gray-500">Loading...</div>
        <div v-else-if="error" class="py-8 text-center text-sm text-red-400">{{ error }}</div>
        <div v-else-if="entries.length === 0" class="py-8 text-center text-sm text-gray-500">No subdirectories</div>
        <ul v-else class="space-y-0.5">
          <li
            v-for="entry in entries"
            :key="entry.path"
            class="flex cursor-pointer items-center gap-2 rounded px-3 py-1.5 text-sm text-gray-300 hover:bg-gray-700"
            @click="navigateTo(entry.path)"
            @dblclick="selectDir(entry.path)"
          >
            <svg class="h-4 w-4 text-blue-400" fill="currentColor" viewBox="0 0 20 20">
              <path d="M2 6a2 2 0 012-2h4l2 2h6a2 2 0 012 2v6a2 2 0 01-2 2H4a2 2 0 01-2-2V6z" />
            </svg>
            <span>{{ entry.name }}</span>
          </li>
        </ul>
      </div>

      <!-- Footer -->
      <div class="flex items-center justify-between border-t border-gray-700 px-4 py-3">
        <span class="truncate text-xs text-gray-500">Selected: {{ currentPath }}</span>
        <div class="flex gap-2">
          <button
            class="rounded px-3 py-1.5 text-sm text-gray-400 hover:bg-gray-700 hover:text-gray-200"
            @click="emit('close')"
          >
            Cancel
          </button>
          <button
            class="rounded bg-blue-500 px-4 py-1.5 text-sm font-medium text-white hover:bg-blue-600"
            @click="confirm"
          >
            Select
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
