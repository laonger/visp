<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useChat } from '../../composables/useChat'
import { useSessions } from '../../composables/useSessions'
import { useModels } from '../../composables/useModels'
import { useQueryClient } from '@tanstack/vue-query'
import CommandPalette from './CommandPalette.vue'
import { type SlashCommand } from '../../utils/commands'

const route = useRoute()
const router = useRouter()
const { store, sendMessage, sendCancel } = useChat()
const { createSession } = useSessions()
const { models } = useModels()
const queryClient = useQueryClient()

const text = ref('')
const textareaEl = ref<HTMLTextAreaElement | null>(null)
const paletteEl = ref<InstanceType<typeof CommandPalette> | null>(null)

const showPalette = computed(() => text.value.startsWith('/'))

const canSend = computed(() => text.value.trim().length > 0 && !store.generating)

function autoResize(): void {
  const el = textareaEl.value
  if (!el) return
  el.style.height = 'auto'
  el.style.height = `${el.scrollHeight}px`
}

function executeCommand(cmd: SlashCommand): void {
  const sessionId = route.params.id as string | undefined

  switch (cmd.name) {
    case '/clear':
      store.reset()
      break
    case '/help':
      store.appendUserMessage('/help')
      // Show help as a status message
      store.$patch({
        messages: [
          ...store.messages,
          {
            id: Date.now(),
            type: 'status' as const,
            content: [
              'Available commands:',
              '  /clear            - Clear all messages',
              '  /help             - Show this help',
              '  /new              - Create a new session',
              '  /list             - List all sessions',
              '  /init [focus...]  - Generate/update AGENTS.md',
              '  /init-agent <name> - Create agent template',
              '  /init-skill <name> - Create skill template',
              '  /model [name]     - Switch model',
              '  /temp <n>         - Set temperature',
              '  /sessions <id>    - Switch session',
            ].join('\n'),
            timestamp: Date.now(),
          },
        ],
      })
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
      queryClient.invalidateQueries({ queryKey: ['sessions'] })
      break
    case '/model': {
      const parts = text.value.trim().split(/\s+/)
      const modelName = parts[1]
      if (modelName && models.value.includes(modelName)) {
        // Send config update - TODO: wire through WS config_update
        console.log('Switch model to', modelName)
      } else {
        // List available models
        store.appendUserMessage('/model')
        store.$patch({
          messages: [
            ...store.messages,
            {
              id: Date.now(),
              type: 'status' as const,
              content: 'Available models:\n' + models.value.map(m => `  ${m}`).join('\n'),
              timestamp: Date.now(),
            },
          ],
        })
      }
      break
    }
    case '/temp': {
      const parts = text.value.trim().split(/\s+/)
      const tempStr = parts[1]
      const temp = parseFloat(tempStr)
      if (!isNaN(temp) && temp >= 0 && temp <= 1) {
        console.log('Set temperature to', temp)
        // TODO: send config_update via WS
      } else {
        store.appendUserMessage(text.value)
        store.$patch({
          messages: [
            ...store.messages,
            {
              id: Date.now(),
              type: 'error' as const,
              content: 'Invalid temperature. Usage: /temp <0.0-1.0>',
              timestamp: Date.now(),
            },
          ],
        })
      }
      break
    }
    case '/sessions': {
      const parts = text.value.trim().split(/\s+/)
      const target = parts[1]
      if (target) {
        // Find session by short ID prefix
        queryClient.invalidateQueries({ queryKey: ['sessions'] })
        // The user will see the list and can click - or we try to match
        console.log('Switch to session', target)
      } else {
        queryClient.invalidateQueries({ queryKey: ['sessions'] })
      }
      break
    }
    default:
      // Daemon commands: send as-is via WS (daemon intercepts)
      if (cmd.handler === 'daemon' && sessionId) {
        sendMessage(text.value.trim(), sessionId)
      }
      break
  }

  text.value = ''
  void nextTick(autoResize)
}

function submit(): void {
  const content = text.value.trim()
  const sessionId = route.params.id
  if (!content || store.generating || typeof sessionId !== 'string') return

  // If it's a slash command, execute locally or forward to daemon
  if (content.startsWith('/')) {
    const parts = content.split(/\s+/)
    const cmdName = parts[0]
    // Find matching command
    const cmd = SLASH_COMMANDS.find(c => c.name === cmdName || c.name.startsWith(cmdName))
    if (cmd) {
      executeCommand(cmd)
      return
    }
    // Unknown command - send as regular text (LLM might interpret it)
  }

  sendMessage(content, sessionId)
  text.value = ''
  void nextTick(autoResize)
}

function onKeydown(event: KeyboardEvent): void {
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
      // Autocomplete: fill in the selected command name
      const cmds = filterCommands(text.value)
      if (cmds.length > 0) {
        const selected = paletteEl.value?.['selectedIndex'] ?? 0
        text.value = cmds[selected]?.usage ?? cmds[0]?.usage ?? text.value
        void nextTick(autoResize)
      }
      return
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault()
      // If palette is open, confirm selection
      const cmds = filterCommands(text.value)
      if (cmds.length > 0) {
        // Use the exact command name, preserve args after space
        const inputParts = text.value.split(/\s+/)
        const selectedCmd = cmds[paletteEl.value?.['selectedIndex'] ?? 0]
        if (selectedCmd && inputParts.length === 1) {
          // No args yet - just fill the command name
          text.value = selectedCmd.name + ' '
          void nextTick(autoResize)
          return
        }
      }
      submit()
      return
    }
    if (event.key === 'Escape') {
      text.value = ''
      void nextTick(autoResize)
      return
    }
  }

  // Normal Enter sends
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault()
    submit()
  }
}

import { SLASH_COMMANDS, filterCommands } from '../../utils/commands'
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
    <div class="flex items-end gap-2">
      <textarea
        ref="textareaEl"
        v-model="text"
        rows="1"
        placeholder="Message visp… (Enter to send, Shift+Enter for newline, / for commands)"
        class="max-h-40 min-h-10 flex-1 resize-none rounded-lg border border-gray-700 bg-gray-900 px-3 py-2 text-sm leading-relaxed text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
        @input="autoResize"
        @keydown="onKeydown"
      />
      <button
        v-if="store.generating"
        type="button"
        class="shrink-0 rounded-lg bg-red-600 px-4 py-2 text-sm font-medium text-white transition-colors hover:bg-red-500"
        @click="sendCancel()"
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
  </div>
</template>
