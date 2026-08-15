<script setup lang="ts">
import { ref, watch } from 'vue'
import { publishGame } from '../../api/client'
import type { PublishResult } from '../../api/types'

const props = defineProps<{
  sessionId: string
  defaultName: string
  coverDataUrl?: string
}>()

const emit = defineEmits<{
  (e: 'close'): void
}>()

const gameName = ref(props.defaultName)
const coverFile = ref<File | null>(null)
const coverPreview = ref('')
const submitting = ref(false)
const errorMsg = ref('')
const result = ref<PublishResult | null>(null)

// dataURL → File（原生实现，不依赖额外依赖）
async function dataURLToFile(dataUrl: string, filename: string): Promise<File> {
  const res = await fetch(dataUrl)
  const blob = await res.blob()
  return new File([blob], filename, { type: blob.type || 'image/png' })
}

// 截图 cover 优先：收到 dataUrl 即转 Blob File 并显示预览；
// 转换失败（fetch 不支持等）静默回退，保持手动选择/无封面
watch(
  () => props.coverDataUrl,
  async (dataUrl) => {
    if (!dataUrl) return
    try {
      const file = await dataURLToFile(dataUrl, 'cover.png')
      coverFile.value = file
      coverPreview.value = URL.createObjectURL(file)
    } catch {
      // 截图转 File 失败 → 回退手动选封面
    }
  },
  { immediate: true },
)

function onCoverChange(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0] ?? null
  coverFile.value = file
  coverPreview.value = file ? URL.createObjectURL(file) : ''
}

function errorMessage(err: unknown): string {
  // ApiError 带 status；422 = daemon 未在项目内找到封面图
  if (typeof err === 'object' && err !== null && (err as { status?: unknown }).status === 422) {
    return '未找到封面图，请选择一张封面图片'
  }
  return err instanceof Error ? err.message : String(err)
}

async function publish() {
  if (submitting.value) return
  submitting.value = true
  errorMsg.value = ''
  try {
    result.value = await publishGame(props.sessionId, gameName.value, coverFile.value ?? undefined)
  } catch (err) {
    errorMsg.value = errorMessage(err)
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4">
    <div class="w-[26rem] max-w-full rounded-lg border border-blue-800/60 bg-gray-900 p-5 shadow-xl">
      <!-- Header -->
      <div class="mb-4 flex items-center justify-between">
        <h3 class="text-sm font-semibold text-gray-100">🚀 发布游戏</h3>
        <button
          type="button"
          class="modal-close-x rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
          @click="emit('close')"
        >
          ✕
        </button>
      </div>

      <!-- Form -->
      <div class="mb-4">
        <label for="game-name" class="mb-1 block text-xs font-medium text-gray-400">游戏名称</label>
        <input
          id="game-name"
          v-model="gameName"
          type="text"
          class="game-name-input w-full rounded border border-gray-700 bg-gray-800 px-3 py-2 text-sm text-gray-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
        />
      </div>

      <div class="mb-4">
        <label for="cover-file" class="mb-1 block text-xs font-medium text-gray-400">封面图片（可选）</label>
        <input
          id="cover-file"
          type="file"
          accept="image/*"
          class="block w-full text-sm text-gray-400 file:mr-3 file:rounded file:border-0 file:bg-gray-700 file:px-3 file:py-1.5 file:text-sm file:text-gray-200"
          @change="onCoverChange"
        />
        <img
          v-if="coverPreview"
          :src="coverPreview"
          alt="封面预览"
          class="cover-preview mt-3 max-h-32 rounded border border-gray-700"
        />
        <p v-else class="mt-2 text-xs text-gray-500">未选择（将自动查找项目内封面）</p>
      </div>

      <!-- Error / Success -->
      <p v-if="errorMsg" class="publish-error mb-3 text-sm text-red-400">{{ errorMsg }}</p>
      <div v-if="result" class="publish-success mb-3 text-sm text-green-400">
        <p>发布成功：{{ result.name }}</p>
        <a :href="result.playUrl" target="_blank" rel="noopener" class="underline hover:text-green-300">
          打开游戏：{{ result.playUrl }}
        </a>
      </div>

      <!-- Actions -->
      <div class="flex justify-end gap-2">
        <button
          type="button"
          class="modal-close-btn rounded border border-gray-600 px-4 py-2 text-sm text-gray-300 hover:bg-gray-800"
          @click="emit('close')"
        >
          关闭
        </button>
        <button
          type="button"
          class="publish-btn rounded bg-blue-600 px-4 py-2 text-sm font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
          :disabled="submitting || !!result"
          @click="publish"
        >
          {{ submitting ? '发布中…' : '发布' }}
        </button>
      </div>
    </div>
  </div>
</template>
