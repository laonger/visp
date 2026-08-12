<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useChat } from '../composables/useChat'

const { store, respondToQuery } = useChat()

const customText = ref('')
const submitting = ref(false)

// Empty options = tool-approval mode (matches CLI behavior).
// Backend sends options: [] and expects selected_index 0/1/2.
const TOOL_APPROVAL_OPTIONS = ['Allow once', 'Deny', 'Always allow']

const displayOptions = computed<string[]>(() => {
  const q = store.pendingQuery
  if (!q) return []
  return q.options.length > 0 ? q.options : TOOL_APPROVAL_OPTIONS
})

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
      <div class="flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-xl border border-gray-700 bg-gray-800 shadow-2xl">
        <!-- Header -->
        <div class="shrink-0 border-b border-gray-700 px-5 py-3">
          <h3 class="text-sm font-semibold text-gray-100">Agent question</h3>
        </div>

        <!-- Scrollable message area (capped, independent scroll) -->
        <div class="shrink-1 overflow-y-auto px-5 py-3" style="max-height: 45vh">
          <pre class="whitespace-pre-wrap break-words text-sm leading-relaxed text-gray-300">{{ store.pendingQuery.message }}</pre>
        </div>

        <!-- Scrollable options area (capped, independent scroll) -->
        <div class="shrink-0 overflow-y-auto border-t border-gray-700 px-5 py-3" style="max-height: 30vh">
          <div class="flex flex-col gap-2">
            <button
              v-for="(option, index) in displayOptions"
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
    </div>
  </Teleport>
</template>
