<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useSessions } from '../../composables/useSessions'
import { useDaemonHealth } from '../../composables/useDaemon'
import SessionItem from './SessionItem.vue'
import DirectoryPicker from '../DirectoryPicker.vue'
import type { SessionDto } from '../../api/types'

const route = useRoute()
const router = useRouter()

const { sessions, isLoading, createSession } = useSessions()
const { isAlive, version } = useDaemonHealth()

const showDirPicker = ref(false)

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
        <li v-for="session in sessions" :key="session.session_id">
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
