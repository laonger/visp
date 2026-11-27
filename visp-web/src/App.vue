<script setup lang="ts">
import { RouterView } from 'vue-router'
import UpdateRequiredOverlay from './components/update/UpdateRequiredOverlay.vue'
import UpdateAvailableModal from './components/update/UpdateAvailableModal.vue'
</script>

<template>
  <RouterView />
  <UpdateAvailableModal />
  <UpdateRequiredOverlay />
</template>
