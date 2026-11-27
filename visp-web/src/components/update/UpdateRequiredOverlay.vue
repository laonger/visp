<script setup lang="ts">
import { computed, onMounted, onUnmounted } from 'vue'
import { storeToRefs } from 'pinia'
import { useUpdateStore } from '../../stores/update'
import { openDownloadUrl } from '../../api/update'

const updateStore = useUpdateStore()
const { status, version, downloadUrl, releaseNotes, canOpenDownload } = storeToRefs(updateStore)

const isRequired = computed(() => status.value === 'required')

// 捕获阶段拦截所有按键：Esc/Tab/Enter 等都不下传到下层 UI。
// 用 window 捕获而非元素监听，避免焦点不在遮罩上时拦截失效。
function onKeydown(event: KeyboardEvent): void {
  if (!isRequired.value) return
  event.preventDefault()
  event.stopPropagation()
  event.stopImmediatePropagation()
}

onMounted(() => {
  window.addEventListener('keydown', onKeydown, true)
})

onUnmounted(() => {
  window.removeEventListener('keydown', onKeydown, true)
})

async function onUpdate(): Promise<void> {
  if (!downloadUrl.value) return
  try {
    await openDownloadUrl(downloadUrl.value)
  } catch (e) {
    // 打开失败不退出阻断态，用户可重试。
    console.error('Failed to open download url:', e)
  }
}
</script>

<template>
  <div
    v-if="isRequired"
    class="fixed inset-0 z-[100] flex items-center justify-center bg-gray-900 p-4"
    @click.stop
    @mousedown.stop
    @mouseup.stop
    @wheel.stop
  >
    <div class="w-[32rem] max-w-full rounded-lg border border-gray-700 bg-gray-800 p-6 shadow-2xl">
      <h2 class="text-lg font-semibold text-gray-100">
        发现新版本 v{{ version }}，必须更新后才能继续使用
      </h2>

      <div
        v-if="releaseNotes"
        class="mt-4 max-h-64 overflow-y-auto whitespace-pre-wrap rounded border border-gray-700 bg-gray-900 p-3 text-sm leading-relaxed text-gray-300"
      >{{ releaseNotes }}</div>

      <div class="mt-6 flex justify-end">
        <button
          type="button"
          class="rounded-lg px-5 py-2 text-sm font-medium transition-colors"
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
