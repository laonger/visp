<script setup lang="ts">
import { storeToRefs } from 'pinia'
import SessionSidebar from '../sidebar/SessionSidebar.vue'
import FileBrowserSidebar from '../sidebar/FileBrowserSidebar.vue'
import TodoSidebar from '../sidebar/TodoSidebar.vue'
import { useChatStore } from '../../stores/chat'
import { useFileBrowserStore } from '../../stores/fileBrowser'

const chatStore = useChatStore()
const fileBrowserStore = useFileBrowserStore()
const { view } = storeToRefs(fileBrowserStore)
</script>

<template>
  <div class="flex h-screen bg-gray-900 text-gray-100">
    <aside class="flex w-64 shrink-0 flex-col border-r border-gray-700 bg-gray-800">
      <!-- View switcher -->
      <div class="flex shrink-0 border-b border-gray-700">
        <button
          class="tab-sessions flex-1 px-3 py-2 text-sm font-medium transition-colors"
          :class="view === 'sessions' ? 'bg-gray-700 text-gray-100' : 'text-gray-400 hover:bg-gray-700 hover:text-gray-200'"
          @click="fileBrowserStore.switchView('sessions')"
        >
          会话列表
        </button>
        <button
          class="tab-files flex-1 px-3 py-2 text-sm font-medium transition-colors"
          :class="view === 'files' ? 'bg-gray-700 text-gray-100' : 'text-gray-400 hover:bg-gray-700 hover:text-gray-200'"
          @click="fileBrowserStore.switchView('files')"
        >
          文件浏览
        </button>
        <button
          class="tab-todo flex-1 px-3 py-2 text-sm font-medium transition-colors"
          :class="view === 'todo' ? 'bg-gray-700 text-gray-100' : 'text-gray-400 hover:bg-gray-700 hover:text-gray-200'"
          @click="fileBrowserStore.switchView('todo')"
        >
          TODO
        </button>
      </div>

      <!-- v-show keeps the sidebar components mounted so their state survives tab switches -->
      <div class="min-h-0 flex-1">
        <SessionSidebar v-show="view === 'sessions'" />
        <FileBrowserSidebar
          v-show="view === 'files'"
          :session-id="chatStore.currentSessionId"
          @preview="fileBrowserStore.openPreview"
        />
        <TodoSidebar v-show="view === 'todo'" :session-id="chatStore.currentSessionId" />
      </div>
    </aside>
    <main class="min-w-0 flex-1 overflow-hidden">
      <slot />
    </main>
  </div>
</template>
