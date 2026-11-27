<script setup lang="ts">
import { computed, nextTick, ref, onMounted, onUnmounted } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useChat } from '../../composables/useChat'
import { useSessions } from '../../composables/useSessions'
import { useModels } from '../../composables/useModels'
import CommandPalette from './CommandPalette.vue'
import SelectionModal, { type SelectionOption } from '../SelectionModal.vue'
import { SLASH_COMMANDS, filterCommands, type SlashCommand } from '../../utils/commands'
import type { SessionDto } from '../../api/types'
import { useUpdateStore } from '../../stores/update'

const HELP_TEXT = [
  '/clear              - Clear all messages',
  '/help               - Show this help',
  '/new                - Create a new session',
  '/list               - List all sessions',
  '/init [focus...]    - Generate/update AGENTS.md',
  '/init-agent <name>  - Create agent template',
  '/init-skill <name>  - Create skill template',
  '/model [name]       - Switch model (no arg: picker)',
  '/temp <n>           - Set temperature',
  '/sessions [id]      - Switch session (no arg: picker)',
].join('\n')

const route = useRoute()
const router = useRouter()
const { store, sendMessage, sendCancel } = useChat()
const { sessions, createSession } = useSessions()
const { models } = useModels()
const updateStore = useUpdateStore()

const text = ref('')
const textareaEl = ref<HTMLTextAreaElement | null>(null)
const paletteEl = ref<InstanceType<typeof CommandPalette> | null>(null)

// ── Selection modal state ──
const selModal = ref<InstanceType<typeof SelectionModal> | null>(null)
const selShow = ref(false)
const selTitle = ref('')
const selOptions = ref<SelectionOption[]>([])
// What to do after the user picks from the selection modal
type SelCallback = (value: string) => void
let selCallback: SelCallback | null = null

// ── Help modal state ──
const helpShow = ref(false)

// ── Image attachment state ──
const fileInputEl = ref<HTMLInputElement | null>(null)
const attachedImages = ref<{ path: string; name: string }[]>([])
const uploading = ref(false)

// ── IME composition state ──
// isComposing from the keyboard event is unreliable: when the user presses
// Enter to confirm a candidate, the keydown fires with isComposing=false.
// Track composition manually to suppress that final Enter.
//
// compositionend fires synchronously BEFORE the subsequent keydown(Enter),
// so we must delay the reset to the next animation frame to keep
// isComposing=true during that keydown.
const isComposing = ref(false)
function onCompositionStart(): void {
  isComposing.value = true
}
function onCompositionEnd(): void {
  requestAnimationFrame(() => {
    isComposing.value = false
  })
}

// A keydown belongs to an IME confirm if the browser reports composition
// active, OR the keyCode is 229 (the standard IME-processing marker used by
// macOS/Windows input methods), OR our manual composition flag is set.
// Some input methods fire the confirm-Enter with isComposing=false but
// keyCode=229, so checking all three covers the IME quirk across platforms.
function isImeEnter(event: KeyboardEvent): boolean {
  if (event.isComposing) return true
  if (event.keyCode === 229) return true
  return isComposing.value
}

const showPalette = computed(() => text.value.startsWith('/'))
// 强制更新（required）时禁用发送——视觉阻断层之外的第二层逻辑兜底。
const canSend = computed(() => (text.value.trim().length > 0 || attachedImages.value.length > 0) && !store.generating && updateStore.status !== 'required')
const sessionId = computed(() => (typeof route.params.id === 'string' ? route.params.id : ''))

function autoResize(): void {
  const el = textareaEl.value
  if (!el) return
  el.style.height = 'auto'
  el.style.height = `${el.scrollHeight}px`
}

// ── Open a selection modal ──
function openSelection(title: string, options: SelectionOption[], cb: SelCallback) {
  selTitle.value = title
  selOptions.value = options
  selCallback = cb
  selShow.value = true
}

// Delegate global keydown to the selection modal while it is open.
// This avoids relying on DOM focus to capture keyboard events.
function onSelModalKeydown(event: KeyboardEvent) {
  if (selShow.value) {
    selModal.value?.onKeydown(event)
  }
}

onMounted(() => {
  window.addEventListener('keydown', onSelModalKeydown)
})

onUnmounted(() => {
  window.removeEventListener('keydown', onSelModalKeydown)
})

function onSelection(value: string) {
  selShow.value = false
  selCallback?.(value)
  selCallback = null
}

function onSelectionClose() {
  selShow.value = false
  selCallback = null
}

// ── Build model selection options ──
function modelOptions(): SelectionOption[] {
  return (models.value ?? []).map(m => ({
    label: m,
    value: m,
  }))
}

// ── Image attachment ──
function triggerFileInput(): void {
  fileInputEl.value?.click()
}

async function onFileSelected(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  if (!input.files || input.files.length === 0) return

  const sid = sessionId.value
  if (!sid) return

  uploading.value = true
  try {
    const { uploadImage } = await import('../../api/client')
    for (const file of Array.from(input.files)) {
      const result = await uploadImage(sid, file)
      attachedImages.value.push({ path: result.path, name: file.name })
    }
  } catch (e) {
    console.error('Image upload failed:', e)
  } finally {
    uploading.value = false
    input.value = '' // reset for re-selection
  }
}

function removeAttachedImage(index: number): void {
  attachedImages.value.splice(index, 1)
}

// ── Build session selection options ──
function sessionOptions(): SelectionOption[] {
  return (sessions.value ?? []).map((s: SessionDto) => ({
    label: s.last_user_message || s.session_id.slice(0, 8),
    description: `${s.model_key} · ${s.status}`,
    value: s.session_id,
  }))
}

// ── Execute a slash command ──
function executeCommand(cmd: SlashCommand) {
  const sessionId = route.params.id as string | undefined
  const inputText = text.value.trim()

  switch (cmd.name) {
    case '/clear':
      store.reset()
      break

    case '/help':
      helpShow.value = true
      break

    case '/new':
      createSession.mutate(
        { project_path: '' },
        {
          onSuccess: (session) => {
            router.push(`/sessions/${session.session_id}`)
          },
        },
      )
      break

    case '/list':
      openSelection(
        'Sessions',
        sessionOptions(),
        (id) => router.push(`/sessions/${id}`),
      )
      break

    case '/model': {
      const parts = inputText.split(/\s+/)
      const modelArg = parts[1]
      if (modelArg && (models.value ?? []).includes(modelArg)) {
        // Direct switch via WS config_update
        sendConfigUpdate({ model_key: modelArg })
      } else if (!modelArg) {
        // No arg: open model picker
        openSelection('Select Model', modelOptions(), (modelKey) => {
          sendConfigUpdate({ model_key: modelKey })
        })
      } else {
        store.appendUserMessage(inputText)
        store.$patch({
          messages: [...store.messages, {
            id: Date.now(),
            type: 'error' as const,
            content: `Unknown model: ${modelArg}`,
            timestamp: Date.now(),
          }],
        })
      }
      break
    }

    case '/temp': {
      const parts = inputText.split(/\s+/)
      const tempStr = parts[1]
      const temp = parseFloat(tempStr)
      if (!isNaN(temp) && temp >= 0 && temp <= 1) {
        sendConfigUpdate({ temperature: temp })
      } else {
        store.appendUserMessage(inputText)
        store.$patch({
          messages: [...store.messages, {
            id: Date.now(),
            type: 'error' as const,
            content: 'Invalid temperature. Usage: /temp <0.0-1.0>',
            timestamp: Date.now(),
          }],
        })
      }
      break
    }

    case '/sessions': {
      const parts = inputText.split(/\s+/)
      const target = parts[1]
      if (target) {
        // Try to match by short ID prefix
        const matched = (sessions.value ?? []).filter(s => s.session_id.startsWith(target))
        if (matched.length === 1) {
          router.push(`/sessions/${matched[0].session_id}`)
        } else if (matched.length > 1) {
          openSelection(`Sessions matching "${target}"`,
            matched.map(s => ({ label: s.last_user_message || s.session_id.slice(0, 8), description: s.session_id, value: s.session_id })),
            (id) => router.push(`/sessions/${id}`),
          )
        } else {
          store.appendUserMessage(inputText)
          store.$patch({
            messages: [...store.messages, {
              id: Date.now(),
              type: 'error' as const,
              content: `No session matching "${target}"`,
              timestamp: Date.now(),
            }],
          })
        }
      } else {
        // No arg: open session picker
        openSelection('Switch Session', sessionOptions(), (id) => router.push(`/sessions/${id}`))
      }
      break
    }

    default:
      // Daemon commands (/init, /init-agent, /init-skill): forward as UserInput
      if (cmd.handler === 'daemon' && sessionId) {
        sendMessage(inputText, sessionId)
      }
      break
  }

  text.value = ''
  void nextTick(autoResize)
}

// ── Send config_update via WS ──
function sendConfigUpdate(config: { model_key?: string; temperature?: number }) {
  const sessionId = route.params.id as string | undefined
  if (!sessionId) return
  const { sendConfigUpdate: wsConfigUpdate } = useChat()
  wsConfigUpdate(sessionId, config)
}

function submit(): void {
  // 强制更新时拒绝一切发送入口（包括 Enter 键直接触发 submit）。
  if (updateStore.status === 'required') return
  const content = text.value.trim()
  const sessionId = route.params.id
  if (!content && attachedImages.value.length === 0) return
  if (store.generating || typeof sessionId !== 'string') return

  // Slash command? (only when there are no attached images)
  if (attachedImages.value.length === 0 && content.startsWith('/')) {
    const cmdName = content.split(/\s+/)[0]
    const cmd = SLASH_COMMANDS.find(c => c.name === cmdName)
    if (cmd) {
      executeCommand(cmd)
      return
    }
    // Unknown command starting with / - send as regular text
  }

  // Build message text: append <image: path> markers for attached images
  let fullText = content
  for (const img of attachedImages.value) {
    fullText += ` <image: ${img.path}>`
  }
  fullText = fullText.trim()

  sendMessage(fullText, sessionId)
  text.value = ''
  attachedImages.value = []
  void nextTick(autoResize)
}

function onKeydown(event: KeyboardEvent): void {
  // If selection modal is open, let it handle keys
  if (selShow.value) return

  // Command palette navigation
  if (showPalette.value) {
    if (event.key === 'ArrowUp') {
      event.preventDefault()
      paletteEl.value?.moveUp()
      return
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      paletteEl.value?.moveDown()
      return
    }
    if (event.key === 'Tab') {
      event.preventDefault()
      const cmds = filterCommands(text.value)
      if (cmds.length > 0) {
        const idx = (paletteEl.value as any)?.selectedIndex ?? 0
        const selected = cmds[idx] ?? cmds[0]
        // Only auto-complete the command name if user hasn't typed args yet
        const parts = text.value.split(/\s+/)
        if (parts.length === 1) {
          text.value = selected.name + ' '
          void nextTick(autoResize)
        }
      }
      return
    }
    if (event.key === 'Enter' && !event.shiftKey && !isImeEnter(event)) {
      event.preventDefault()
      const cmds = filterCommands(text.value)
      if (cmds.length > 0) {
        const parts = text.value.split(/\s+/)
        if (parts.length === 1) {
          // No args yet - auto-complete command name and let user type args
          const idx = (paletteEl.value as any)?.selectedIndex ?? 0
          text.value = cmds[idx].name + ' '
          void nextTick(autoResize)
          return
        }
      }
      submit()
      return
    }
    if (event.key === 'Escape') {
      text.value = ''
      attachedImages.value = []
      void nextTick(autoResize)
      return
    }
  }

  // Normal Enter sends
  if (event.key === 'Enter' && !event.shiftKey && !isImeEnter(event)) {
    event.preventDefault()
    submit()
  }
}
</script>

<template>
  <div class="relative px-4 pb-3">
    <CommandPalette
      ref="paletteEl"
      :show="showPalette"
      :input="text"
      @select="executeCommand"
      @close="text = ''"
    />
    <!-- Attached image previews -->
    <div
      v-if="attachedImages.length > 0"
      class="mb-2 flex flex-wrap gap-2"
    >
      <div
        v-for="(img, idx) in attachedImages"
        :key="img.path"
        class="group relative"
      >
        <div
          class="flex items-center gap-2 rounded-lg border border-gray-700 bg-gray-800 px-2 py-1 text-xs text-gray-300"
        >
          <span>🖼 {{ img.name }}</span>
          <button
            type="button"
            class="text-gray-500 hover:text-red-400"
            @click="removeAttachedImage(idx)"
          >
            ✕
          </button>
        </div>
      </div>
    </div>
    <div class="flex items-end gap-2">
      <!-- Image attach button -->
      <button
        type="button"
        :disabled="store.generating || uploading"
        :title="uploading ? 'Uploading…' : 'Attach image'"
        class="shrink-0 rounded-lg border border-gray-700 bg-gray-900 px-3 py-2 text-sm text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-200 disabled:cursor-not-allowed disabled:opacity-50"
        @click="triggerFileInput"
      >
        <span v-if="uploading">⏳</span>
        <span v-else>+</span>
      </button>
      <!-- Preview game button -->
      <button
        type="button"
        title="Preview game"
        class="shrink-0 rounded-lg border border-gray-700 bg-gray-900 px-3 py-2 text-sm text-gray-400 transition-colors hover:bg-gray-800 hover:text-gray-200"
        @click="store.setGamePreviewOpen(true)"
      >
        🎮 预览游戏
      </button>
      <!-- Hidden file input -->
      <input
        ref="fileInputEl"
        type="file"
        accept="image/png,image/jpeg,image/gif,image/webp"
        multiple
        class="hidden"
        @change="onFileSelected"
      />
      <textarea
        ref="textareaEl"
        v-model="text"
        rows="1"
        placeholder="Message visp… (Enter to send, Shift+Enter for newline, / for commands)"
        class="max-h-40 min-h-10 flex-1 resize-none rounded-lg border border-gray-700 bg-gray-900 px-3 py-2 text-sm leading-relaxed text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
        @input="autoResize"
        @keydown="onKeydown"
        @compositionstart="onCompositionStart"
        @compositionend="onCompositionEnd"
      />
      <button
        v-if="store.generating"
        type="button"
        class="shrink-0 rounded-lg bg-red-600 px-4 py-2 text-sm font-medium text-white transition-colors hover:bg-red-500"
        @click="sendCancel(sessionId)"
      >
        Stop
      </button>
      <button
        v-else
        type="button"
        :disabled="!canSend"
        class="shrink-0 rounded-lg px-4 py-2 text-sm font-medium transition-colors"
        :class="
          canSend
            ? 'bg-blue-600 text-white hover:bg-blue-500'
            : 'cursor-not-allowed bg-gray-700 text-gray-500'
        "
        @click="submit"
      >
        Send
      </button>
    </div>

    <!-- Selection modal for /model, /sessions, /list -->
    <SelectionModal
      ref="selModal"
      :show="selShow"
      :title="selTitle"
      :options="selOptions"
      @select="onSelection"
      @close="onSelectionClose"
    />

    <!-- Help modal -->
    <div
      v-if="helpShow"
      class="fixed inset-0 z-50 flex items-start justify-center bg-black/60 pt-20"
      @click.self="helpShow = false"
      @keydown.escape="helpShow = false"
    >
      <div
        class="w-[28rem] overflow-hidden rounded-lg border border-gray-700 bg-gray-800 shadow-xl"
        tabindex="0"
        @keydown.escape="helpShow = false"
      >
        <div class="border-b border-gray-700 px-4 py-3">
          <h2 class="text-sm font-semibold text-gray-100">Available Commands</h2>
        </div>
        <div class="px-4 py-3">
          <pre class="whitespace-pre-wrap text-sm text-gray-300">{{ HELP_TEXT }}</pre>
        </div>
        <div class="border-t border-gray-700 px-4 py-2 text-xs text-gray-500">
          Esc to close
        </div>
      </div>
    </div>
  </div>
</template>
