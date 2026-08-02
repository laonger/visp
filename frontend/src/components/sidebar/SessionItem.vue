<script setup lang="ts">
import { useRouter } from 'vue-router'
import type { SessionDto } from '../../api/types'

defineProps<{
  session: SessionDto
  active: boolean
}>()

const router = useRouter()

const statusColors: Record<string, string> = {
  idle: 'bg-gray-500',
  running: 'bg-blue-500',
  completed: 'bg-green-500',
  error: 'bg-red-500',
}

function statusColor(status: string): string {
  return statusColors[status] ?? 'bg-gray-500'
}
</script>

<template>
  <button
    class="w-full rounded-md px-3 py-2 text-left transition-colors"
    :class="active ? 'bg-blue-500/10 ring-1 ring-inset ring-blue-500' : 'hover:bg-gray-700'"
    @click="router.push(`/sessions/${session.session_id}`)"
  >
    <div class="flex items-center justify-between gap-2">
      <span class="truncate text-sm text-gray-100">
        {{ session.last_user_message || 'New session' }}
      </span>
      <span
        class="shrink-0 rounded-full px-2 py-0.5 text-[10px] font-medium text-white"
        :class="statusColor(session.status)"
      >
        {{ session.status }}
      </span>
    </div>
    <div class="mt-1 truncate text-xs text-gray-400">{{ session.model_key }}</div>
  </button>
</template>
