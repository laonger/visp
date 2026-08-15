<script setup lang="ts">
import { computed, onBeforeUnmount, watch } from 'vue'
import { useRoute } from 'vue-router'
import { storeToRefs } from 'pinia'
import AppLayout from '../components/layout/AppLayout.vue'
import ChatTimeline from '../components/chat/ChatTimeline.vue'
import SubagentDrawer from '../components/chat/SubagentDrawer.vue'
import GamePreviewDrawer from '../components/chat/GamePreviewDrawer.vue'
import FilePreviewDrawer from '../components/chat/FilePreviewDrawer.vue'
import UsageBadge from '../components/chat/UsageBadge.vue'
import UserQueryPanel from '../components/chat/UserQueryPanel.vue'
import MessageComposer from '../components/composer/MessageComposer.vue'
import { useChat } from '../composables/useChat'
import { useChatStore } from '../stores/chat'
import { useFileBrowserStore } from '../stores/fileBrowser'

const route = useRoute()
const { ensureSession, disconnectWs } = useChat()

const chatStore = useChatStore()
const fileBrowserStore = useFileBrowserStore()
const { previewFile } = storeToRefs(fileBrowserStore)

const sessionId = computed<string | undefined>(() =>
  typeof route.params.id === 'string' ? route.params.id : undefined,
)

watch(
  sessionId,
  (id) => {
    if (id) {
      void ensureSession(id)
    } else {
      disconnectWs()
    }
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  disconnectWs()
})
</script>

<template>
  <AppLayout>
    <div class="flex h-full min-h-0">
      <!-- Chat area: shrinks when game preview drawer opens -->
      <div class="flex min-w-0 flex-1 flex-col">
        <template v-if="sessionId">
          <div class="flex h-full min-h-0 flex-col">
            <ChatTimeline class="min-h-0 flex-1" />

            <div class="shrink-0 border-t border-gray-700 bg-gray-800">
              <!-- 固定面板：输入栏上方，读 pendingQuery（不传 msg） -->
              <UserQueryPanel v-if="chatStore.pendingQuery" />
              <div class="flex items-center justify-end px-4 pt-2">
                <UsageBadge />
              </div>
              <MessageComposer />
            </div>
          </div>
        </template>

        <template v-else>
          <div class="flex h-full flex-col items-center justify-center p-8">
            <h2 class="text-xl font-semibold text-gray-100">Welcome to visp</h2>
            <p class="mt-2 text-sm text-gray-400">
              Select a session from the sidebar or create a new one to get started.
            </p>
          </div>
        </template>
      </div>

      <!-- Drawers -->
      <GamePreviewDrawer />
      <FilePreviewDrawer
        :open="!!previewFile"
        :file="previewFile"
        :session-id="sessionId ?? null"
        @close="fileBrowserStore.closePreview"
      />
    </div>

    <SubagentDrawer />
  </AppLayout>
</template>
