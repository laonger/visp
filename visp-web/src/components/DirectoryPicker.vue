<script setup lang="ts">
import { ref, watch, onMounted } from 'vue'
import { browseDirs, type DirEntry } from '../api/client'

const props = defineProps<{ show: boolean }>()
const emit = defineEmits<{
  (e: 'select', path: string): void
  (e: 'close'): void
}>()

// ── Native directory picker (Tauri desktop) ──────────────────────────
// When running inside the Tauri webview, use the OS folder picker
// (tauri-plugin-dialog) instead of the in-app browser.
const isTauri = !!window.__TAURI_INTERNALS__

// Guards against opening the OS dialog multiple times (e.g. when the
// show prop toggles while a dialog is already pending).
let dialogPending = false

async function pickWithNativeDialog(): Promise<string | null> {
  const { open } = await import('@tauri-apps/plugin-dialog')
  const selected = await open({
    directory: true,
    multiple: false,
    title: 'Select Project Directory',
  })
  return typeof selected === 'string' ? selected : null
}

// ── Fallback: custom directory browser (plain browser mode) ──────────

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

async function handleOpen() {
  if (isTauri) {
    if (dialogPending) return
    dialogPending = true
    try {
      const path = await pickWithNativeDialog()
      if (path) {
        emit('select', path)
      } else {
        // User cancelled the OS dialog — close the picker.
        emit('close')
      }
    } catch (e) {
      // A failed/rejected dialog IPC call (e.g. the channel is busy while
      // the agent is reasoning) must not leave the picker panel hanging on
      // "Opening system folder picker…" forever.
      console.error('native directory picker failed:', e)
      emit('close')
    } finally {
      dialogPending = false
    }
  } else {
    loadDir()
  }
}

onMounted(() => {
  // In native mode the picker opens the OS dialog directly; the in-app
  // browser only matters for browser mode.
  if (!isTauri) {
    loadDir()
  }
})

watch(() => props.show, (show) => {
  if (show) {
    if (isTauri) {
      void handleOpen()
    } else {
      loadDir()
    }
  }
})
</script>

<template>
  <!-- Native mode: show a lightweight backdrop while the OS dialog is open -->
  <div
    v-if="show && isTauri"
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/40"
  >
    <div class="rounded-lg border border-gray-700 bg-gray-800 px-6 py-4 text-sm text-gray-300 shadow-xl">
      Opening system folder picker…
    </div>
  </div>

  <!-- Browser mode: custom directory browser modal -->
  <div
    v-else-if="show"
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
    @click.self="emit('close')"
  >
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
          class="rounded border border-gray-600 px-2 py-0.5 text-xs text-gray-300 hover:bg-gray-700 disabled:opacity-40"
          :disabled="!parentPath"
          @click="goUp"
        >
          ↑ Up
        </button>
        <div class="min-w-0 flex-1 truncate text-xs text-gray-400" :title="currentPath">
          {{ currentPath || 'Loading…' }}
        </div>
      </div>

      <!-- Directory entries -->
      <div class="min-h-0 flex-1 overflow-y-auto p-2">
        <div v-if="loading" class="px-2 py-4 text-center text-sm text-gray-500">Loading…</div>
        <div v-else-if="error" class="px-2 py-4 text-center text-sm text-red-400">{{ error }}</div>
        <div v-else-if="entries.length === 0" class="px-2 py-4 text-center text-sm text-gray-500">
          No subdirectories
        </div>
        <button
          v-for="entry in entries"
          :key="entry.path"
          class="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-sm text-gray-200 hover:bg-gray-700"
          @click="navigateTo(entry.path)"
          @dblclick="selectDir(entry.path)"
        >
          <span class="text-yellow-500">📁</span>
          <span class="min-w-0 flex-1 truncate">{{ entry.name }}</span>
        </button>
      </div>

      <!-- Footer -->
      <div class="flex justify-end gap-2 border-t border-gray-700 px-4 py-3">
        <button
          class="rounded border border-gray-600 px-3 py-1 text-xs text-gray-300 hover:bg-gray-700"
          @click="emit('close')"
        >
          Cancel
        </button>
        <button
          class="rounded bg-blue-500 px-3 py-1 text-xs font-medium text-white hover:bg-blue-600"
          @click="confirm"
        >
          Select This Folder
        </button>
      </div>
    </div>
  </div>
</template>
