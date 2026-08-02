<script setup lang="ts">
import { ref, watch } from 'vue'
import { useChat } from '../composables/useChat'

const { store, respondToQuery } = useChat()

const customText = ref('')
const submitting = ref(false)

watch(
  () => store.pendingQuery,
  () => {
    customText.value = ''
    submitting.value = false
  },
)

function chooseOption(index: number): void {
  const query = store.pendingQuery
  if (!query || submitting.value) return
  submitting.value = true
  respondToQuery(query.queryId, index)
}

function submitCustom(): void {
  const query = store.pendingQuery
  if (!query || submitting.value) return
  submitting.value = true
  // selected_index = -1 signals a custom text answer to the daemon.
  respondToQuery(query.queryId, -1, customText.value)
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="store.pendingQuery"
      class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-gray-700 bg-gray-800 p-5 shadow-2xl">
        <h3 class="text-sm font-semibold text-gray-100">Agent question</h3>
        <p class="mt-2 whitespace-pre-wrap break-words text-sm leading-relaxed text-gray-300">
          {{ store.pendingQuery.message }}
        </p>

        <div class="mt-4 flex flex-col gap-2">
          <button
            v-for="(option, index) in store.pendingQuery.options"
            :key="index"
            type="button"
            :disabled="submitting"
            class="rounded-lg border border-gray-600 bg-gray-700 px-3 py-2 text-left text-sm text-gray-100 transition-colors hover:border-blue-500 hover:bg-gray-600 disabled:cursor-not-allowed disabled:opacity-60"
            @click="chooseOption(index)"
          >
            {{ option }}
          </button>
        </div>

        <div v-if="store.pendingQuery.allowOther" class="mt-4">
          <textarea
            v-model="customText"
            rows="2"
            placeholder="Type a custom response…"
            class="w-full resize-none rounded-lg border border-gray-600 bg-gray-700 px-3 py-2 text-sm leading-relaxed text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
          />
          <div class="mt-2 flex justify-end">
            <button
              type="button"
              :disabled="submitting"
              class="rounded-lg bg-blue-600 px-4 py-1.5 text-sm font-medium text-white transition-colors hover:bg-blue-500 disabled:cursor-not-allowed disabled:opacity-60"
              @click="submitCustom"
            >
              Submit
            </button>
          </div>
        </div>
      </div>
    </div>
  </Teleport>
</template>
