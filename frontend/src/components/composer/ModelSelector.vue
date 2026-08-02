<script setup lang="ts">
import { ref } from 'vue'
import { useModels } from '../../composables/useModels'
import { useChat } from '../../composables/useChat'

const props = defineProps<{ sessionId: string }>()

const { models } = useModels()
const { sendConfigUpdate } = useChat()

const selected = ref('')

function onModelChange(event: Event): void {
  const key = (event.target as HTMLSelectElement).value
  if (!key) return
  selected.value = key
  sendConfigUpdate(props.sessionId, { model_key: key })
}
</script>

<template>
  <select
    v-if="models.length"
    :value="selected"
    title="Model"
    class="max-w-48 rounded-md border border-gray-700 bg-gray-700 px-2 py-1 text-xs text-gray-200 focus:outline-none focus:ring-1 focus:ring-blue-500"
    @change="onModelChange"
  >
    <option value="" disabled>Select model</option>
    <option v-for="model in models" :key="model" :value="model">
      {{ model }}
    </option>
  </select>
</template>
