<script setup lang="ts">
import { computed, onMounted, onUnmounted } from 'vue'
import { storeToRefs } from 'pinia'
import { useUpdateStore } from '../../stores/update'
import { openDownloadUrl } from '../../api/update'

const updateStore = useUpdateStore()
const { status, version, downloadUrl, releaseNotes, canOpenDownload } = storeToRefs(updateStore)

const isAvailable = computed(() => status.value === 'available')

// 复用 SelectionModal 的遮罩 + Esc 关闭惯例。
function onKeydown(event: KeyboardEvent): void {
  if (isAvailable.value && event.key === 'Escape') {
    event.preventDefault()
    updateStore.dismiss()
  }
}

onMounted(() => {
  window.addEventListener('keydown', onKeydown)
})

onUnmounted(() => {
  window.removeEventListener('keydown', onKeydown)
})

async function onUpdate(): Promise<void> {
  if (!downloadUrl.value) return
  try {
    await openDownloadUrl(downloadUrl.value)
  } catch (e) {
    console.error('Failed to open download url:', e)
  }
}
</script>

<template>
  <div
    v-if="isAvailable"
    class="fixed inset-0 z-50 flex items-start justify-center bg-black/60 pt-20"
    @click.self="updateStore.dismiss()"
  >
    <div class="w-[28rem] max-w-full overflow-hidden rounded-lg border border-gray-700 bg-gray-800 shadow-xl">
      <div class="border-b border-gray-700 px-4 py-3">
        <h2 class="text-sm font-semibold text-gray-100">发现新版本 v{{ version }}</h2>
      </div>

      <div class="px-4 py-3">
        <div
          v-if="releaseNotes"
          class="max-h-64 overflow-y-auto whitespace-pre-wrap rounded border border-gray-700 bg-gray-900 p-3 text-sm leading-relaxed text-gray-300"
        >{{ releaseNotes }}</div>
        <p v-else class="text-sm text-gray-400">新版本已发布，建议更新以获得最新功能与修复。</p>
      </div>

      <div class="flex justify-end gap-2 border-t border-gray-700 px-4 py-3">
        <button
          type="button"
          class="rounded-lg bg-gray-700 px-4 py-2 text-sm font-medium text-gray-200 transition-colors hover:bg-gray-600"
          @click="updateStore.dismiss()"
        >
          暂不更新
        </button>
        <button
          type="button"
          class="rounded-lg px-4 py-2 text-sm font-medium transition-colors"
          :class="
            canOpenDownload
              ? 'bg-blue-600 text-white hover:bg-blue-500'
              : 'cursor-not-allowed bg-gray-700 text-gray-500'
          "
          :disabled="!canOpenDownload"
          @click="onUpdate"
        >
          立即更新
        </button>
      </div>
    </div>
  </div>
</template>
