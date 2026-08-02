<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useSessions } from '../../composables/useSessions'
import { useDaemonHealth } from '../../composables/useDaemon'
import SessionItem from './SessionItem.vue'
import type { SessionDto } from '../../api/types'

const route = useRoute()
const router = useRouter()

const { sessions, isLoading, createSession } = useSessions()
const { isAlive, version } = useDaemonHealth()

const showNewInput = ref(false)
const newProjectPath = ref('')

function isActive(session: SessionDto): boolean {
  return route.params.id === session.session_id
}

function handleCreate() {
  const path = newProjectPath.value.trim()
  if (!path) return
  createSession.mutate(
    { project_path: path },
    {
      onSuccess: (session: SessionDto) => {
        newProjectPath.value = ''
        showNewInput.value = false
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
      <h1 class="text-sm font-semibold text-gray-100">visp</h1>
      <button
        class="rounded bg-blue-500 px-2.5 py-1 text-xs font-medium text-white transition-colors hover:bg-blue-600"
        @click="showNewInput = true"
      >
        New Session
      </button>
    </div>

    <!-- New session inline input -->
    <div v-if="showNewInput" class="border-b border-gray-700 px-4 py-2">
      <input
        v-model="newProjectPath"
        type="text"
        placeholder="/path/to/project"
        class="w-full rounded bg-gray-700 px-2 py-1 text-sm text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
        @keyup.enter="handleCreate"
        @keyup.esc="showNewInput = false"
      />
      <div class="mt-2 flex justify-end gap-3">
        <button class="text-xs text-gray-400 hover:text-gray-200" @click="showNewInput = false">
          Cancel
        </button>
        <button
          class="rounded bg-blue-500 px-2 py-0.5 text-xs font-medium text-white transition-colors hover:bg-blue-600 disabled:cursor-not-allowed disabled:opacity-50"
          :disabled="createSession.isPending.value || !newProjectPath.trim()"
          @click="handleCreate"
        >
          Create
        </button>
      </div>
    </div>

    <!-- Daemon health -->
    <div class="flex items-center gap-2 border-b border-gray-700 px-4 py-2">
      <span class="inline-block h-2 w-2 rounded-full" :class="isAlive ? 'bg-green-500' : 'bg-red-500'"></span>
      <span class="text-xs text-gray-400">Daemon {{ isAlive ? `v${version}` : 'offline' }}</span>
    </div>

    <!-- Session list -->
    <div class="flex-1 overflow-y-auto p-2">
      <div v-if="isLoading" class="p-4 text-center text-sm text-gray-500">Loading sessions...</div>
      <div v-else-if="sessions && sessions.length === 0" class="p-4 text-center text-sm text-gray-500">
        No sessions yet
      </div>
      <ul v-else class="space-y-1">
        <li v-for="session in sessions" :key="session.session_id">
          <SessionItem :session="session" :active="isActive(session)" />
        </li>
      </ul>
    </div>
  </div>
</template>
