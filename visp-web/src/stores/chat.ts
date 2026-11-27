import { defineStore } from 'pinia'
import type { SerializableAgentEvent, MessageDto, SubagentState, ChildSessionDto, SubagentStatus, WsClientMessage } from '../api/types'
import { fetchChildSessions, uploadImage } from '../api/client'
import { captureFrame } from '../utils/captureFrame'

export interface Message {
  id: number
  type: 'user' | 'assistant' | 'thinking' | 'tool_call' | 'tool_result' | 'status' | 'error' | 'usage' | 'image' | 'user_query'
  content: string
  callId?: string
  toolName?: string
  toolResult?: string
  toolError?: boolean
  agentName?: string
  code?: string
  // Image-specific fields
  imagePath?: string
  imageMimeType?: string
  imageRemoteUrl?: string | null
  fromUser?: boolean
  // User-query-specific fields
  queryId?: string
  options?: string[]
  allowOther?: boolean
  answered?: boolean
  selectedIndex?: number // -1 = 自定义文本回答
  customText?: string
  timestamp: number
}

export interface ToolCallState {
  callId: string
  toolName: string
  arguments: string
  result?: string
  isError?: boolean
}

export interface UserQuery {
  queryId: string
  message: string
  options: string[]
  allowOther: boolean
}

export interface UsageAccumulator {
  inputTokens: number
  outputTokens: number
  toolCalls: number
}

let nextMessageId = 1

/// 注册 WS client 消息发送器（由 useChat 在建立连接时注入）。
/// store 不直接持有 WebSocket，避免重复连接。
let wsSender: ((msg: WsClientMessage) => void) | null = null

export function registerWsSender(sender: ((msg: WsClientMessage) => void) | null) {
  wsSender = sender
}

/// dataURL → File（与 PublishGameModal 同款原生实现，不依赖额外依赖）
async function dataURLToFile(dataUrl: string, filename: string): Promise<File> {
  const res = await fetch(dataUrl)
  const blob = await res.blob()
  return new File([blob], filename, { type: blob.type || 'image/png' })
}

function stringifyContent(content: unknown): string {
  if (typeof content === 'string') return content
  try {
    return JSON.stringify(content, null, 2)
  } catch {
    return String(content)
  }
}

function extractThinkingText(content: unknown): string {
  if (typeof content === 'string') return content
  if (content && typeof content === 'object') {
    const obj = content as Record<string, unknown>
    if (typeof obj.thinking === 'string') return obj.thinking
  }
  // Fallback
  return stringifyContent(content)
}

// Built-in sub-agent names (matching visp-agent/src/builtin_agents.rs).
// Used to detect agent calls in restored history (where no WS events
// provide sub-session IDs).
const BUILTIN_AGENT_NAMES = new Set([
  'default',
  'explorer',
  'fixer',
  'painter',
  'vision',
  'oracle',
  'designer',
  'librarian',
])

function parseTaskPrompt(argumentsJson: string): string {
  try {
    const parsed = JSON.parse(argumentsJson) as Record<string, unknown>
    if (typeof parsed.prompt === 'string') return parsed.prompt
    return ''
  } catch {
    return ''
  }
}

const IMAGE_MARKER = '<image: '

/// Parse `<image: path>` / `<image: | url>` / `<image: path | url>` markers
/// from text content and split into multiple Message objects (text + image).
/// Matches CLI's split_image_markers logic (crates/visp-cli/src/image.rs).
function splitImageMarkers(
  content: string,
  baseType: Message['type'],
  agentName?: string,
): Message[] {
  const messages: Message[] = []
  let searchFrom = 0

  while (true) {
    const relStart = content.indexOf(IMAGE_MARKER, searchFrom)
    if (relStart === -1) break

    const pathStart = relStart + IMAGE_MARKER.length
    const relEnd = content.indexOf('>', pathStart)
    if (relEnd === -1) break

    // Text segment before the marker (skip if empty)
    const textBefore = content.slice(searchFrom, relStart)
    if (textBefore) {
      messages.push({
        id: nextMessageId++,
        type: baseType,
        content: textBefore,
        agentName,
        timestamp: Date.now(),
      })
    }

    // Parse marker content: `path`, `| url`, or `path | url`
    const raw = content.slice(pathStart, relEnd).trim()
    let path = ''
    let remoteUrl: string | null = null
    if (raw.includes('|')) {
      const idx = raw.indexOf('|')
      path = raw.slice(0, idx).trim()
      const u = raw.slice(idx + 1).trim()
      remoteUrl = u || null
    } else {
      path = raw
    }

    messages.push({
      id: nextMessageId++,
      type: 'image',
      content: '',
      imagePath: path || undefined,
      imageRemoteUrl: remoteUrl,
      fromUser: baseType === 'user',
      timestamp: Date.now(),
    })

    searchFrom = relEnd + 1
  }

  // Remaining text after last marker
  if (searchFrom < content.length) {
    const remaining = content.slice(searchFrom)
    if (remaining) {
      messages.push({
        id: nextMessageId++,
        type: baseType,
        content: remaining,
        agentName,
        timestamp: Date.now(),
      })
    }
  }

  // If no markers found, return original content as single message
  if (messages.length === 0) {
    messages.push({
      id: nextMessageId++,
      type: baseType,
      content,
      agentName,
      timestamp: Date.now(),
    })
  }

  return messages
}

function mapMessageType(role: string, kind: string): Message['type'] | null {
  // Skip system and status messages in history
  if (kind === 'system' || kind === 'status') return null
  if (kind === 'user') return 'user'
  if (kind === 'thinking') return 'thinking'
  if (kind === 'tool_call') return 'tool_call'
  if (kind === 'tool_result') return 'tool_result'
  if (kind === 'error') return 'error'
  if (role === 'user') return 'user'
  if (role === 'assistant') return 'assistant'
  return null
}

/// 解析 assistant 文本中的 [USER_QUERY]...[/USER_QUERY] 标记。
/// 实时流由后端发 user_query 事件，历史恢复没有事件流，
/// 需要在此把标记解析成只读 user_query 消息。
/// 返回 null 表示文本不含完整标记（保持原样）。
function parseUserQueryMarker(text: string): { message: string; options: string[]; allowOther: boolean } | null {
  const closePos = text.lastIndexOf('[/USER_QUERY]')
  if (closePos === -1) return null
  const beforeClose = text.slice(0, closePos)
  const openPos = beforeClose.lastIndexOf('[USER_QUERY')
  if (openPos === -1) return null
  const headerEnd = beforeClose.indexOf(']', openPos)
  if (headerEnd === -1) return null
  const header = beforeClose.slice(openPos, headerEnd + 1)
  const allowOther = header.includes('allow_other=true')
  const body = beforeClose.slice(headerEnd + 1).trim()
  if (!body) return null
  let message = ''
  let options: string[] = []
  for (const line of body.split('\n')) {
    const trimmed = line.trim()
    if (trimmed.startsWith('- ')) options.push(trimmed.slice(2))
    else if (message === '') message = trimmed
  }
  return { message, options, allowOther }
}

/// 从文本中剔除完整 [USER_QUERY...]...[/USER_QUERY] 标记（含 header 变体）。
const USER_QUERY_MARKER_RE = /\[USER_QUERY[^\]]*\][\s\S]*?\[\/USER_QUERY\]/g

export const useChatStore = defineStore('chat', {
  state: () => ({
    messages: [] as Message[],
    streamingText: '',
    streamingAgentName: '',
    generating: false,
    toolCalls: new Map<string, ToolCallState>(),
    pendingQuery: null as UserQuery | null,
    usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 } as UsageAccumulator,
    error: null as string | null,
    currentSessionId: null as string | null,
    projectPath: null as string | null,
    subagents: new Map<string, SubagentState>(),
    agentCallBindings: new Map<string, string>(),
    activeSubagentId: null as string | null,
    gamePreviewOpen: false,
    // 预览抽屉 iframe 引用（由 GamePreviewDrawer 渲染后写入）
    previewIframeEl: null as HTMLIFrameElement | null,
  }),

  actions: {
    appendUserMessage(text: string) {
      if (text.includes(IMAGE_MARKER)) {
        const split = splitImageMarkers(text, 'user')
        for (const m of split) {
          this.messages.push(m)
        }
      } else {
        this.messages.push({
          id: nextMessageId++,
          type: 'user',
          content: text,
          timestamp: Date.now(),
        })
      }
    },

    loadHistory(msgs: MessageDto[]) {
      this.messages = []
      this.toolCalls = new Map()
      this.agentCallBindings = new Map()
      this.subagents = new Map()

      // First pass: create messages and populate toolCalls map
      for (const m of msgs) {
        const type = mapMessageType(m.role, m.kind)
        if (!type) continue

        let callId = m.tool_call_id
        let toolName: string | undefined
        let content = m.content

        // For tool_call messages, parse tool_calls JSON to extract
        // callId / toolName / arguments (the content field is empty for
        // tool_call kind in the backend).
        if (type === 'tool_call' && m.tool_calls) {
          try {
            const calls = JSON.parse(m.tool_calls) as Array<{
              id: string
              name: string
              arguments: string
            }>
            if (calls.length > 0) {
              const first = calls[0]!
              // assistant 调用工具前说的话存在 content 里（agent_loop 把
              // text_buffer 写入 ToolCall 消息的 content）。解析成功后 content
              // 会被 arguments 覆盖，故先作为独立 assistant 消息保留，否则
              // 这些文本会随历史恢复而丢失。
              if (m.content && m.content.trim()) {
                this.messages.push({
                  id: nextMessageId++,
                  type: 'assistant',
                  content: m.content,
                  timestamp: Date.now(),
                })
              }
              callId = first.id
              toolName = first.name
              content = first.arguments
              this.toolCalls.set(first.id, {
                callId: first.id,
                toolName: first.name,
                arguments: first.arguments,
              })
            }
          } catch {
            // fall back to raw content
          }
        }

        // For assistant/user/tool_result messages, split <image: ...> markers
        // into separate image messages (matching CLI's split_image_markers).
        // tool_result keeps the markers in its content (see agent_loop.rs:
        // "The markers are kept in the tool message content"), so history
        // restore needs the same split to show images.
        if (
          (type === 'assistant' || type === 'user' || type === 'tool_result') &&
          content.includes(IMAGE_MARKER)
        ) {
          const split = splitImageMarkers(content, type)
          for (const sm of split) {
            // Text segments of a tool_result must keep the fields that the
            // tool_call folding logic relies on.
            if (sm.type === 'tool_result') {
              sm.callId = callId
              sm.toolName = toolName
              sm.toolError = m.tool_result_is_error ?? undefined
              sm.toolResult = m.content
            }
            this.messages.push(sm)
          }
        } else if (type === 'assistant' && content.includes('[USER_QUERY')) {
          // 历史恢复：解析 [USER_QUERY] 标记为只读 user_query 消息
          // （实时流由后端发 user_query 事件，历史不走事件流）。
          const parsed = parseUserQueryMarker(content)
          if (parsed) {
            // 标记之外的文本保留为独立 assistant 消息
            const stripped = content.replace(USER_QUERY_MARKER_RE, '').trim()
            if (stripped) {
              this.messages.push({
                id: nextMessageId++,
                type: 'assistant',
                content: stripped,
                timestamp: Date.now(),
              })
            }
            this.messages.push({
              id: nextMessageId++,
              type: 'user_query',
              content: parsed.message,
              options: parsed.options,
              allowOther: parsed.allowOther,
              answered: true,
              timestamp: Date.now(),
            })
          } else {
            // 标记不完整：保持原 assistant 文本
            this.messages.push({
              id: nextMessageId++,
              type,
              content,
              callId,
              toolName,
              toolError: m.tool_result_is_error ?? undefined,
              timestamp: Date.now(),
            })
          }
        } else {
          this.messages.push({
            id: nextMessageId++,
            type,
            content,
            callId,
            toolName,
            toolError: m.tool_result_is_error ?? undefined,
            timestamp: Date.now(),
          })
        }

        // 解析 images_json 生成图片消息（紧跟所属消息之后）
        if (m.images_json) {
          try {
            const images = JSON.parse(m.images_json) as Array<{ path: string; mime_type?: string }>
            for (const img of images) {
              this.messages.push({
                id: nextMessageId++,
                type: 'image',
                content: '',
                imagePath: img.path,
                imageMimeType: img.mime_type,
                fromUser: type === 'user',
                timestamp: Date.now(),
              })
            }
          } catch { /* 非法 JSON 忽略 */ }
        }
      }

      // Second pass: pair tool_result with its tool_call to set result/isError
      for (const m of msgs) {
        if (m.kind !== 'tool_result' || !m.tool_call_id) continue
        const existing = this.toolCalls.get(m.tool_call_id)
        if (existing) {
          existing.result = m.content
          existing.isError = m.tool_result_is_error ?? false
        }
      }

      // Third pass: detect agent calls without a real sub-session (fallback).
      // Real sub-sessions are loaded by loadChildSessions() and will replace
      // these synthetic entries. This fallback ensures the card at least
      // shows agent name + prompt + result when sub-session data is unavailable.
      for (const m of msgs) {
        if (m.kind !== 'tool_call' || !m.tool_calls) continue
        let calls: Array<{ id: string; name: string; arguments: string }> | null = null
        try {
          calls = JSON.parse(m.tool_calls) as Array<{ id: string; name: string; arguments: string }>
        } catch {
          continue
        }
        if (!calls || calls.length === 0) continue
        const call = calls[0]!
        if (!BUILTIN_AGENT_NAMES.has(call.name)) continue
        const prompt = parseTaskPrompt(call.arguments)
        if (!prompt) continue

        const tc = this.toolCalls.get(call.id)
        if (!tc) continue

        const subSessionId = `history-${call.id}`
        this.agentCallBindings.set(call.id, subSessionId)
        this.subagents.set(subSessionId, {
          agentName: call.name,
          status: tc.isError ? 'error' : 'done',
          messages: [],
          streamingText: '',
          usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
          associatedCallId: call.id,
          taskPrompt: prompt,
          result: tc.result ?? null,
          isError: tc.isError ?? false,
        })
      }
    },

    /// Load real child sessions (sub-agent messages) from the backend and
    /// replace synthetic fallback entries with actual sub-session data.
    async loadChildSessions(sessionId: string) {
      let children: ChildSessionDto[]
      try {
        children = await fetchChildSessions(sessionId)
      } catch {
        return // keep fallback synthetic entries
      }

      for (const child of children) {
        const subMessages: Message[] = []
        const subToolCalls = new Map<string, ToolCallState>()

        // Parse child messages (same logic as loadHistory first/second pass)
        for (const m of child.messages) {
          const type = mapMessageType(m.role, m.kind)
          if (!type) continue

          let callId = m.tool_call_id
          let toolName: string | undefined
          let content = m.content

          if (type === 'tool_call' && m.tool_calls) {
            try {
              const calls = JSON.parse(m.tool_calls) as Array<{
                id: string
                name: string
                arguments: string
              }>
              if (calls.length > 0) {
                const first = calls[0]!
                // assistant 调用工具前说的话存在 content 里，解析成功后
                // content 会被 arguments 覆盖，先作为独立 assistant 消息保留
                if (m.content && m.content.trim()) {
                  subMessages.push({
                    id: nextMessageId++,
                    type: 'assistant',
                    content: m.content,
                    timestamp: Date.now(),
                  })
                }
                callId = first.id
                toolName = first.name
                content = first.arguments
                subToolCalls.set(first.id, {
                  callId: first.id,
                  toolName: first.name,
                  arguments: first.arguments,
                })
              }
            } catch {
              // fall back to raw content
            }
          }

          if (
            (type === 'assistant' || type === 'user' || type === 'tool_result') &&
            content.includes(IMAGE_MARKER)
          ) {
            const split = splitImageMarkers(content, type)
            for (const sm of split) {
              // Text segments of a tool_result must keep the fields that the
              // tool_call folding logic relies on.
              if (sm.type === 'tool_result') {
                sm.callId = callId
                sm.toolName = toolName
                sm.toolError = m.tool_result_is_error ?? undefined
                sm.toolResult = m.content
              }
              subMessages.push(sm)
            }
            continue
          }

          subMessages.push({
            id: nextMessageId++,
            type,
            content,
            callId,
            toolName,
            toolError: m.tool_result_is_error ?? undefined,
            toolResult: type === 'tool_result' ? m.content : undefined,
            timestamp: Date.now(),
          })
        }

        // Pair tool_result with tool_call in sub-session messages
        for (const m of child.messages) {
          if (m.kind !== 'tool_result' || !m.tool_call_id) continue
          const existing = subToolCalls.get(m.tool_call_id)
          if (existing) {
            existing.result = m.content
            existing.isError = m.tool_result_is_error ?? false
          }
        }

        // Determine sub-agent status from last tool_result error or presence
        const hasError = subMessages.some((m) => m.toolError === true)
        const status: SubagentStatus = hasError ? 'error' : 'done'

        // Find the task prompt: look for a tool_call in the main session
        // whose toolName matches this child's agent_name, and extract prompt.
        const taskPrompt = this.findTaskPromptForAgent(child.agent_name)

        // Find the result from the main session's tool_result for this agent
        const result = this.findResultForAgent(child.agent_name)

        // Remove synthetic fallback entry if it exists
        const syntheticId = this.findSyntheticSubId(child.agent_name)
        if (syntheticId) {
          this.subagents.delete(syntheticId)
          // Remove its binding too
          for (const [callId, subId] of this.agentCallBindings) {
            if (subId === syntheticId) {
              this.agentCallBindings.delete(callId)
              break
            }
          }
        }

        // Bind the main session's tool_call to this real sub-session
        this.bindAgentCall(child.agent_name, child.session_id, taskPrompt)

        this.subagents.set(child.session_id, {
          agentName: child.agent_name,
          status,
          messages: subMessages,
          streamingText: '',
          usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
          associatedCallId: this.findCallIdForAgent(child.agent_name) ?? null,
          taskPrompt: taskPrompt ?? '',
          result: result ?? null,
          isError: hasError,
        })
      }
    },

    // ── Helper methods for agent call binding in history ──

    /// Find the task prompt for an agent by scanning main-session tool_calls
    /// whose toolName matches the agent name.
    findTaskPromptForAgent(agentName: string): string | undefined {
      for (const m of this.messages) {
        if (m.type === 'tool_call' && m.toolName === agentName && m.callId) {
          const tc = this.toolCalls.get(m.callId)
          if (tc) return parseTaskPrompt(tc.arguments)
        }
      }
      return undefined
    },

    /// Find the result content for an agent's tool_call from the main session.
    findResultForAgent(agentName: string): string | undefined {
      for (const m of this.messages) {
        if (m.type === 'tool_call' && m.toolName === agentName && m.callId) {
          const tc = this.toolCalls.get(m.callId)
          if (tc?.result) return tc.result
        }
      }
      return undefined
    },

    /// Find the call_id of the first unbound tool_call matching agentName.
    findCallIdForAgent(agentName: string): string | undefined {
      for (const m of this.messages) {
        if (
          m.type === 'tool_call' &&
          m.toolName === agentName &&
          m.callId &&
          !this.agentCallBindings.has(m.callId)
        ) {
          return m.callId
        }
      }
      // Fallback: return any matching call_id (may already be bound to synthetic)
      for (const m of this.messages) {
        if (m.type === 'tool_call' && m.toolName === agentName && m.callId) {
          return m.callId
        }
      }
      return undefined
    },

    /// Find a synthetic sub-session ID (history-*) for a given agent name.
    findSyntheticSubId(agentName: string): string | undefined {
      for (const [subId, sub] of this.subagents) {
        if (subId.startsWith('history-') && sub.agentName === agentName) {
          return subId
        }
      }
      return undefined
    },

    /// Bind a main-session tool_call to a real sub-session ID.
    /// Removes any prior synthetic binding for the same agent.
    bindAgentCall(agentName: string, subSessionId: string, _taskPrompt: string | undefined) {
      // Find the matching unbound tool_call (or one bound to a synthetic ID)
      for (const m of this.messages) {
        if (m.type !== 'tool_call' || m.toolName !== agentName || !m.callId) continue
        const existingBinding = this.agentCallBindings.get(m.callId)
        if (!existingBinding || existingBinding.startsWith('history-')) {
          this.agentCallBindings.set(m.callId, subSessionId)
          return
        }
      }
    },

    handleEvent(event: SerializableAgentEvent) {
      const ev = event.event
      const mainId = this.currentSessionId

      // Sub-agent events: parent is the main session
      if (mainId && event.parent_session_id === mainId) {
        this.handleSubagentEvent(event)
        return
      }

      // Events from unrelated sessions (e.g. deeper nesting) are ignored
      if (mainId && event.session_id !== mainId) {
        return
      }

      switch (ev.type) {
        case 'text_delta':
          this.streamingText += ev.delta
          this.streamingAgentName = event.agent_name
          break
        case 'thinking_block': {
          const content = extractThinkingText(ev.content)
          const last = this.messages[this.messages.length - 1]
          // Same block streaming snapshot (no response in between): overwrite
          if (last && last.type === 'thinking' && !this.streamingText) {
            last.content = content
          } else {
            // A response has streamed since the last thinking: flush it first
            if (this.streamingText) {
              this.messages.push({
                id: nextMessageId++,
                type: 'assistant',
                content: this.streamingText,
                agentName: this.streamingAgentName || undefined,
                timestamp: Date.now(),
              })
              this.streamingText = ''
              this.streamingAgentName = ''
            }
            this.messages.push({
              id: nextMessageId++,
              type: 'thinking',
              content,
              timestamp: Date.now(),
            })
          }
          break
        }
        case 'tool_call':
          this.toolCalls.set(ev.call_id, {
            callId: ev.call_id,
            toolName: ev.tool_name,
            arguments: ev.arguments,
          })
          this.messages.push({
            id: nextMessageId++,
            type: 'tool_call',
            content: ev.arguments,
            callId: ev.call_id,
            toolName: ev.tool_name,
            timestamp: Date.now(),
          })
          break
        case 'tool_result': {
          const existing = this.toolCalls.get(ev.call_id)
          if (existing) {
            existing.result = ev.content
            existing.isError = ev.is_error
          }
          // Sync the associated subagent's status and result
          const subSessionId = this.agentCallBindings.get(ev.call_id)
          if (subSessionId) {
            const sub = this.subagents.get(subSessionId)
            if (sub) {
              sub.status = ev.is_error ? 'error' : 'done'
              sub.result = ev.content
              sub.isError = ev.is_error
            }
          }
          this.messages.push({
            id: nextMessageId++,
            type: 'tool_result',
            content: ev.content,
            callId: ev.call_id,
            toolName: ev.tool_name,
            toolResult: ev.content,
            toolError: ev.is_error,
            timestamp: Date.now(),
          })
          break
        }
        case 'status_update':
          this.messages.push({
            id: nextMessageId++,
            type: 'status',
            content: ev.message,
            timestamp: Date.now(),
          })
          break
        case 'error':
          this.error = ev.message
          this.generating = false
          this.messages.push({
            id: nextMessageId++,
            type: 'error',
            content: ev.message,
            code: ev.code,
            timestamp: Date.now(),
          })
          break
        case 'usage_info':
          this.usage.inputTokens += ev.input_tokens
          this.usage.outputTokens += ev.output_tokens
          this.usage.toolCalls += ev.tool_calls
          break
        case 'user_query':
          this.pendingQuery = {
            queryId: ev.query_id,
            message: ev.message,
            options: ev.options,
            allowOther: ev.allow_other,
          }
          this.messages.push({
            id: nextMessageId++,
            type: 'user_query',
            content: ev.message,
            queryId: ev.query_id,
            options: ev.options,
            allowOther: ev.allow_other,
            answered: false,
            timestamp: Date.now(),
          })
          break
        case 'image_block':
          // Flush any pending streaming text first
          if (this.streamingText) {
            this.messages.push({
              id: nextMessageId++,
              type: 'assistant',
              content: this.streamingText,
              agentName: this.streamingAgentName || undefined,
              timestamp: Date.now(),
            })
            this.streamingText = ''
          }
          this.messages.push({
            id: nextMessageId++,
            type: 'image',
            content: '',
            imagePath: ev.path,
            imageMimeType: ev.mime_type,
            imageRemoteUrl: ev.remote_url,
            timestamp: Date.now(),
          })
          break
        case 'image_error':
          this.messages.push({
            id: nextMessageId++,
            type: 'error',
            content: `[图片加载失败: ${ev.reason}]`,
            timestamp: Date.now(),
          })
          break
        case 'done':
          this.generating = false
          if (this.streamingText) {
            this.messages.push({
              id: nextMessageId++,
              type: 'assistant',
              content: this.streamingText,
              agentName: this.streamingAgentName || undefined,
              timestamp: Date.now(),
            })
            this.streamingText = ''
            this.streamingAgentName = ''
          }
          break
        case 'game_preview_open':
          // Opened only when the agent explicitly calls open_game_preview
          this.setGamePreviewOpen(true)
          break
        case 'capture_game_preview':
          // 异步截图流程（等 iframe → captureFrame → 上传 → 回 WS），不阻塞事件循环
          void this.handleCaptureGamePreview(ev.request_id)
          break
        case 'spawn_request':
          // Ignored in Phase 1
          break
      }
    },

    handleSubagentEvent(event: SerializableAgentEvent) {
      const subSessionId = event.session_id
      let sub = this.subagents.get(subSessionId)
      if (!sub) {
        sub = {
          agentName: event.agent_name,
          status: 'running',
          messages: [],
          streamingText: '',
          usage: { inputTokens: 0, outputTokens: 0, toolCalls: 0 },
          associatedCallId: null,
          taskPrompt: '',
          result: null,
          isError: false,
        }
        this.subagents.set(subSessionId, sub)
        this.associateSubagent(sub, subSessionId)
      }
      const ev = event.event
      switch (ev.type) {
        case 'thinking_block': {
          const content = extractThinkingText(ev.content)
          const last = sub.messages[sub.messages.length - 1]
          // Same block streaming snapshot (no response in between): overwrite
          if (last && last.type === 'thinking' && !sub.streamingText) {
            last.content = content
          } else {
            // A response has streamed since the last thinking: flush it first
            if (sub.streamingText) {
              sub.messages.push({
                id: nextMessageId++,
                type: 'assistant',
                content: sub.streamingText,
                agentName: sub.agentName,
                timestamp: Date.now(),
              })
              sub.streamingText = ''
            }
            sub.messages.push({
              id: nextMessageId++,
              type: 'thinking',
              content,
              timestamp: Date.now(),
            })
          }
          break
        }
        case 'tool_call':
          sub.messages.push({
            id: nextMessageId++,
            type: 'tool_call',
            content: ev.arguments,
            callId: ev.call_id,
            toolName: ev.tool_name,
            timestamp: Date.now(),
          })
          break
        case 'tool_result':
          sub.messages.push({
            id: nextMessageId++,
            type: 'tool_result',
            content: ev.content,
            callId: ev.call_id,
            toolName: ev.tool_name,
            toolResult: ev.content,
            toolError: ev.is_error,
            timestamp: Date.now(),
          })
          break
        case 'status_update':
          sub.messages.push({
            id: nextMessageId++,
            type: 'status',
            content: ev.message,
            timestamp: Date.now(),
          })
          break
        case 'error':
          sub.status = 'error'
          sub.messages.push({
            id: nextMessageId++,
            type: 'error',
            content: ev.message,
            code: ev.code,
            timestamp: Date.now(),
          })
          break
        case 'text_delta':
          sub.streamingText += ev.delta
          break
        case 'done':
          if (sub.streamingText) {
            sub.messages.push({
              id: nextMessageId++,
              type: 'assistant',
              content: sub.streamingText,
              agentName: sub.agentName,
              timestamp: Date.now(),
            })
            sub.streamingText = ''
          }
          break
        case 'usage_info':
          sub.usage.inputTokens += ev.input_tokens
          sub.usage.outputTokens += ev.output_tokens
          sub.usage.toolCalls += ev.tool_calls
          break
        case 'image_block':
          if (sub.streamingText) {
            sub.messages.push({
              id: nextMessageId++,
              type: 'assistant',
              content: sub.streamingText,
              agentName: sub.agentName,
              timestamp: Date.now(),
            })
            sub.streamingText = ''
          }
          sub.messages.push({
            id: nextMessageId++,
            type: 'image',
            content: '',
            imagePath: ev.path,
            imageMimeType: ev.mime_type,
            imageRemoteUrl: ev.remote_url,
            timestamp: Date.now(),
          })
          break
        case 'image_error':
          sub.messages.push({
            id: nextMessageId++,
            type: 'error',
            content: `[图片加载失败: ${ev.reason}]`,
            timestamp: Date.now(),
          })
          break
        case 'user_query':
        case 'spawn_request':
          break
      }
    },

    // Match the nearest unbound tool_call with the same agent name in the
    // main flow and bind it to this subagent session (CLI-style name+order).
    associateSubagent(sub: SubagentState, subSessionId: string) {
      for (let i = this.messages.length - 1; i >= 0; i--) {
        const m = this.messages[i]
        if (
          m.type === 'tool_call' &&
          m.toolName === sub.agentName &&
          m.callId !== undefined &&
          !this.agentCallBindings.has(m.callId)
        ) {
          this.agentCallBindings.set(m.callId, subSessionId)
          sub.associatedCallId = m.callId
          sub.taskPrompt = parseTaskPrompt(m.content)
          return
        }
      }
    },

    clearPendingQuery() {
      this.pendingQuery = null
    },

    /// 标记一条 user_query 消息为已答（selectedIndex=-1 表示自定义文本）。
    /// 找不到对应消息时仅清空 pendingQuery，不抛错。
    answerQuery(queryId: string, selectedIndex: number, customText?: string) {
      const msg = this.messages.find((m) => m.type === 'user_query' && m.queryId === queryId)
      if (msg) {
        msg.answered = true
        msg.selectedIndex = selectedIndex
        msg.customText = customText
      }
      this.clearPendingQuery()
    },

    setGamePreviewOpen(open: boolean) {
      this.gamePreviewOpen = open
    },

    /// GamePreviewDrawer 渲染/卸载 iframe 时同步引用（供截图 handler 使用）。
    setPreviewIframe(el: HTMLIFrameElement | null) {
      this.previewIframeEl = el
    },

    /// capture_game_preview 流程：确保抽屉打开 → 等 iframe 就绪 → captureFrame
    /// → 上传会话 images → 回 WS capture_response。任何失败发空 path（Rust 侧判空回传错误）。
    async handleCaptureGamePreview(requestId: string) {
      if (!this.gamePreviewOpen) this.setGamePreviewOpen(true)
      if (!this.currentSessionId) {
        this.sendCaptureResponse(requestId, '')
        return
      }
      const iframe = await this.waitForPreviewIframe(5000)
      if (!iframe) {
        this.sendCaptureResponse(requestId, '')
        return
      }
      const shot = await captureFrame(iframe)
      if (!('dataUrl' in shot)) {
        this.sendCaptureResponse(requestId, '')
        return
      }
      let file: File
      try {
        file = await dataURLToFile(shot.dataUrl, `screenshot_${requestId}.png`)
      } catch {
        this.sendCaptureResponse(requestId, '')
        return
      }
      try {
        const { path } = await uploadImage(this.currentSessionId, file)
        this.sendCaptureResponse(requestId, path)
      } catch {
        this.sendCaptureResponse(requestId, '')
      }
    },

    /// 轮询等预览 iframe 出现（预览刚打开时 iframe 尚未渲染/加载），最多等 timeoutMs。
    waitForPreviewIframe(timeoutMs: number): Promise<HTMLIFrameElement | null> {
      return new Promise((resolve) => {
        const start = Date.now()
        const tick = () => {
          const el = this.previewIframeEl
          if (el?.contentWindow) {
            resolve(el)
            return
          }
          if (Date.now() - start >= timeoutMs) {
            resolve(null)
            return
          }
          setTimeout(tick, 100)
        }
        tick()
      })
    },

    sendCaptureResponse(requestId: string, path: string) {
      wsSender?.({ type: 'capture_response', request_id: requestId, path })
    },

    setProjectPath(path: string | null) {
      this.projectPath = path
    },

    reset() {
      this.messages = []
      this.streamingText = ''
      this.streamingAgentName = ''
      this.generating = false
      this.toolCalls = new Map()
      this.pendingQuery = null
      this.usage = { inputTokens: 0, outputTokens: 0, toolCalls: 0 }
      this.error = null
      this.projectPath = null
      this.subagents = new Map()
      this.agentCallBindings = new Map()
      this.activeSubagentId = null
      this.gamePreviewOpen = false
      this.previewIframeEl = null
    },

    setGenerating(value: boolean) {
      this.generating = value
    },

    setActiveSubagent(id: string | null) {
      this.activeSubagentId = id
    },
  },
})
