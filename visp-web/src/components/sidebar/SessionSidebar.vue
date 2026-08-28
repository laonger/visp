<script setup lang="ts">
import { ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useSessions } from '../../composables/useSessions'
import { useDaemonHealth } from '../../composables/useDaemon'
import { useChatStore } from '../../stores/chat'
import { useFileBrowserStore } from '../../stores/fileBrowser'
import SessionItem from './SessionItem.vue'
import DirectoryPicker from '../DirectoryPicker.vue'
import type { SessionDto } from '../../api/types'

const route = useRoute()
const router = useRouter()

const { sessions, isLoading, createSession, refetch } = useSessions()
const { isAlive, version } = useDaemonHealth()
const chatStore = useChatStore()
const fileBrowserStore = useFileBrowserStore()

const showDirPicker = ref(false)

// ── Session context menu (native, Tauri 2) ───────────────────────────
// Right-clicking a session pops up a system-native context menu via
// @tauri-apps/api/menu. A fresh menu is created per right-click so the
// "copy session id" action always captures the right-clicked session.
async function openContextMenu(_event: MouseEvent, session: SessionDto) {
  // Pure-browser dev mode: no native menu available, just ignore.
  if (!window.__TAURI_INTERNALS__) {
    console.info('context menu is only available in the Tauri app')
    return
  }
  const { Menu, MenuItem } = await import('@tauri-apps/api/menu')
  const item = await MenuItem.new({
    id: 'copy-session-id',
    text: '复制会话 id',
    action: () => {
      // Same pattern as markdown.ts: flash feedback regardless of outcome.
      navigator.clipboard.writeText(session.session_id).catch((e) => {
        console.error('copy session id failed:', e)
      })
    },
  })
  const menu = await Menu.new({ items: [item] })
  await menu.popup()
}

// Keep the session-list titles in sync: when a user message is sent, the
// session's last_user_message (shown as the title) changes, but the query
// result stays stale until refetched. Refresh when the user-message count
// grows so the sidebar shows e.g. "打砖块游戏" instead of "New session".
let lastUserMsgCount = -1
watch(
  () => chatStore.messages.filter((m) => m.type === 'user').length,
  (count) => {
    if (lastUserMsgCount !== -1 && count > lastUserMsgCount) {
      void refetch()
    }
    lastUserMsgCount = count
  },
  { immediate: true },
)

function isActive(session: SessionDto): boolean {
  return route.params.id === session.session_id
}

function handleSelectPath(path: string) {
  showDirPicker.value = false
  createSession.mutate(
    { project_path: path },
    {
      onSuccess: (session: SessionDto) => {
        router.push(`/sessions/${session.session_id}`)
        // 创建会话后默认切到 TODO tab 展示项目 TODO
        fileBrowserStore.switchView('todo')
      },
    },
  )
}
</script>

<template>
  <div class="flex h-full flex-col">
    <!-- Header -->
    <div class="flex items-center justify-between border-b border-gray-700 px-4 py-3">
      <div class="flex items-center gap-2">
        <span
          class="inline-block h-2 w-2 rounded-full"
          :class="isAlive ? 'bg-green-500' : 'bg-red-500'"
        />
        <h1 class="text-sm font-semibold text-gray-100">visp</h1>
        <span v-if="version" class="text-xs text-gray-500">v{{ version }}</span>
      </div>
      <button
        class="rounded bg-blue-500 px-2.5 py-1 text-xs font-medium text-white transition-colors hover:bg-blue-600 disabled:opacity-50"
        :disabled="createSession.isPending.value"
        @click="showDirPicker = true"
      >
        New Session
      </button>
    </div>

    <!-- Session list -->
    <div class="flex-1 overflow-y-auto px-2 py-2">
      <div v-if="isLoading" class="px-2 py-4 text-center text-sm text-gray-500">
        Loading...
      </div>
      <div v-else-if="!sessions || sessions.length === 0" class="px-2 py-8 text-center text-sm text-gray-500">
        No sessions yet
      </div>
      <ul v-else class="space-y-1">
        <li
          v-for="session in sessions"
          :key="session.session_id"
          @contextmenu.prevent="openContextMenu($event, session)"
        >
          <SessionItem
            :session="session"
            :active="isActive(session)"
            @click="router.push(`/sessions/${session.session_id}`)"
          />
        </li>
      </ul>
    </div>

    <!-- Directory picker modal -->
    <DirectoryPicker
      :show="showDirPicker"
      @select="handleSelectPath"
      @close="showDirPicker = false"
    />
  </div>
</template>
