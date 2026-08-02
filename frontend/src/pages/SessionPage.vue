<script setup lang="ts">
import { useRoute } from 'vue-router'
import AppLayout from '../components/layout/AppLayout.vue'

const route = useRoute()
</script>

<template>
  <AppLayout>
    <div class="flex h-full flex-col items-center justify-center p-8">
      <template v-if="route.params.id">
        <h2 class="text-xl font-semibold text-gray-100">Chat view coming soon</h2>
        <p class="mt-2 text-sm text-gray-400">Session {{ route.params.id }}</p>
      </template>
      <template v-else>
        <h2 class="text-xl font-semibold text-gray-100">Welcome to visp</h2>
        <p class="mt-2 text-sm text-gray-400">
          Select a session from the sidebar or create a new one to get started.
        </p>
      </template>
    </div>
  </AppLayout>
</template>
