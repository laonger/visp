<script setup lang="ts">
import SessionSidebar from '../sidebar/SessionSidebar.vue'
</script>

<template>
  <div class="flex h-screen bg-gray-900 text-gray-100">
    <aside class="flex w-64 shrink-0 flex-col border-r border-gray-700 bg-gray-800">
      <SessionSidebar />
    </aside>
    <main class="min-w-0 flex-1 overflow-hidden">
      <slot />
    </main>
  </div>
</template>
