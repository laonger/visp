<script setup lang="ts">
import { ref, computed, watch, nextTick, onBeforeUnmount } from 'vue'
import { useChatStore } from '../../stores/chat'
import { getApiBase } from '../../api/config'
import { fetchSession } from '../../api/client'
import { inferGameName } from '../../utils/gameName'
import { captureFrame } from '../../utils/captureFrame'
import { encodePreviewPath, resolvePreviewEntry } from '../../utils/previewEntry'
import PublishGameModal from './PublishGameModal.vue'

const store = useChatStore()

const iframeKey = ref(0)
const iframeRef = ref<HTMLIFrameElement | null>(null)
const publishOpen = ref(false)
const defaultGameName = ref('')
const coverDataUrl = ref('')
const previewError = ref(false)
const previewEntryPath = ref('index.html')
let watchWs: WebSocket | null = null
let reloadTimer: ReturnType<typeof setTimeout> | null = null

const previewUrl = computed(() => {
  if (!store.currentSessionId) return ''
const previewUrl = computed(() => {
  if (!store.currentSessionId) return ''
  return `${getApiBase()}/sessions/${store.currentSessionId}/preview/${encodePreviewPath(previewEntryPath.value)}?_=${iframeKey.value}`
})
})

const watchUrl = computed(() => {
  if (!store.currentSessionId) return ''
  // Convert http(s):// to ws(s):// for the watch endpoint
  const apiBase = getApiBase()
  const wsBase = apiBase.replace(/^http/, 'ws')
  return `${wsBase}/sessions/${store.currentSessionId}/preview/watch`
})

function reload() {
  iframeKey.value++
  previewError.value = false
}

function onIframeLoad() {
  previewError.value = false
  focusIframe()
}

function onIframeError() {
  previewError.value = true
}

function focusIframe() {
  // WKWebView 中 iframe 不会自动获得焦点，需显式 focus 才能接收键盘事件
  iframeRef.value?.contentWindow?.focus()
}

function openInNewTab() {
  if (previewUrl.value) {
    window.open(previewUrl.value, '_blank')
  }
}

async function openPublish() {
  if (!store.currentSessionId) return
  try {
    const session = await fetchSession(store.currentSessionId)
    const lastUser =
      store.messages.filter((m) => m.type === 'user').at(-1)?.content || session.last_user_message
    defaultGameName.value = await inferGameName(
      store.currentSessionId,
      session.project_path,
      lastUser,
    )
  } catch {
    defaultGameName.value = ''
  }
  // 触发 iframe 截图（异步，不阻塞弹窗打开；失败回退手动选封面）
  const iframe = iframeRef.value
  if (iframe) {
    void captureFrame(iframe).then((r) => {
      if ('dataUrl' in r) coverDataUrl.value = r.dataUrl
    })
  }
  publishOpen.value = true
}

function close() {
  store.setGamePreviewOpen(false)
}

function connectWatcher() {
  disconnectWatcher()
  if (!watchUrl.value) return

  watchWs = new WebSocket(watchUrl.value)

  watchWs.onmessage = () => {
    // Debounce reloads: if multiple files change in quick succession,
    // only reload once after the last change.
    if (reloadTimer) clearTimeout(reloadTimer)
    reloadTimer = setTimeout(() => {
      reload()
    }, 300)
  }

  watchWs.onerror = () => {
    // Silent error - the watcher will auto-disconnect. The user can still
    // manually reload with the ↻ button.
  }
}

function disconnectWatcher() {
  if (reloadTimer) {
    clearTimeout(reloadTimer)
    reloadTimer = null
  }
  if (watchWs) {
    watchWs.close()
    watchWs = null
  }
}

// 抽屉打开/iframe 重建（reload/加载）时把 iframe 引用同步到 store，
// 供 capture_game_preview 截图 handler 使用。关闭/卸载时清空。
function syncIframeRef() {
  store.setPreviewIframe(iframeRef.value ?? null)
}

watch(iframeRef, syncIframeRef)

// Connect watcher when drawer opens, disconnect when it closes
watch(
  [() => store.gamePreviewOpen, () => store.currentSessionId] as const,
  ([open, sessionId]) => {
    if (open) {
      previewEntryPath.value = 'index.html'
      if (sessionId) {
        void resolvePreviewEntry(sessionId).then((path) => {
          if (store.gamePreviewOpen && store.currentSessionId === sessionId) {
            previewEntryPath.value = path
          }
        })
      }
      connectWatcher()
      // 抽屉 DOM 渲染完成后聚焦 iframe，确保游戏能接收键盘事件
      nextTick(focusIframe)
    } else {
      disconnectWatcher()
    }
  },
)

onBeforeUnmount(() => {
  store.setPreviewIframe(null)
  disconnectWatcher()
})
</script>

<template>
  <div
    v-if="store.gamePreviewOpen && previewUrl"
    class="game-preview-drawer h-full w-3/5 shrink-0 border-l border-blue-800/60 bg-gray-900 shadow-xl transition-all duration-300"
  >
    <!-- Header -->
    <div class="flex items-center justify-between border-b border-blue-800/40 px-4 py-3">
      <div class="flex items-center gap-2">
        <span class="text-sm font-semibold text-blue-400">🎮 Game Preview</span>
      </div>
      <div class="flex items-center gap-2">
        <button
          type="button"
          class="publish-btn rounded px-2 py-1 text-sm text-blue-400 transition-colors hover:bg-gray-800 hover:text-blue-300"
          title="Publish"
          @click="openPublish"
        >
          🚀 发布
        </button>
        <button
          type="button"
          class="reload-btn rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
          title="Reload"
          @click="reload"
        >
          ↻
        </button>
        <button
          type="button"
          class="rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
          title="Open in new tab"
          @click="openInNewTab"
        >
          ↗
        </button>
        <button
          type="button"
          class="rounded p-1 text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-100"
          title="Close"
          @click="close"
        >
          ✕
        </button>
      </div>
    </div>

    <!-- Game iframe -->
    <div class="h-[calc(100%-3.5rem)] w-full" @click="focusIframe">
      <div v-if="previewError" class="flex h-full w-full items-center justify-center text-sm text-red-400">
        预览加载失败
      </div>
      <iframe
        v-else
        ref="iframeRef"
        :key="iframeKey"
        :src="previewUrl"
        class="h-full w-full border-0"
        sandbox="allow-scripts allow-same-origin allow-pointer-lock"
        allow="autoplay; fullscreen; gamepad; accelerometer; gyroscope"
        title="Game Preview"
        @load="onIframeLoad"
        @error="onIframeError"
      />
    </div>

    <!-- Publish modal -->
    <PublishGameModal
      v-if="publishOpen"
      :session-id="store.currentSessionId ?? ''"
      :default-name="defaultGameName"
      :cover-data-url="coverDataUrl"
      @close="publishOpen = false"
    />
  </div>
</template>
