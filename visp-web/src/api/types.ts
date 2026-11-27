// TypeScript types matching the daemon's HTTP/WS protocol

import type { Message } from '../stores/chat'

export interface SessionDto {
  session_id: string
  status: string
  project_path: string
  model_key: string
  model: string
  last_user_message: string
  available_models: string[]
  model_keys: string[]
  parent_id?: string
}

export interface MessageDto {
  role: string
  kind: string
  content: string
  tool_call_id?: string
  tool_calls?: string
  tool_result_is_error?: boolean
  images_json?: string
}

export interface ChildSessionDto {
  session_id: string
  agent_name: string
  messages: MessageDto[]
}

export interface HealthDto {
  alive: boolean
  version: string
  uptime_seconds: number
}

export interface ClientVersionDto {
  version: string | null
  download_url: string | null
  release_notes: string | null
  force_update: boolean
  needs_update: boolean
}

export interface CreateSessionBody {
  project_path: string
  model_key?: string
}

export interface PublishResult {
  gameId: string
  name: string
  playUrl: string
  zipUrl: string
  createdAt: string
}

export type ProjectFileKind = 'dir' | 'text' | 'image' | 'other'

export interface ProjectFileEntry {
  name: string
  path: string
  kind: ProjectFileKind
}

export interface ProjectFilesResult {
  current: string
  parent: string
  entries: ProjectFileEntry[]
}

// ── WebSocket client -> server messages ──

export type WsClientMessage =
  | { type: 'user_input'; text: string; session_id: string; request_id: string }
  | { type: 'config_update'; session_id: string; config: { model_key?: string; temperature?: number } }
  | { type: 'user_response'; query_id: string; selected_index: number; text?: string | null }
  | { type: 'cancel'; session_id: string }
  | { type: 'join_session'; session_id: string }
  | { type: 'capture_response'; request_id: string; path: string; error?: string }

// ── WebSocket server -> client messages (SerializableAgentEvent) ──

export interface SerializableAgentEvent {
  session_id: string
  agent_name: string
  parent_session_id: string | null
  parent_session_name: string | null
  event: SerializableEvent
}

export type SerializableEvent =
  | { type: 'text_delta'; delta: string }
  | { type: 'thinking_block'; content: unknown }
  | { type: 'usage_info'; input_tokens: number; output_tokens: number; tool_calls: number; cache_creation_input_tokens: number; cache_read_input_tokens: number }
  | { type: 'tool_call'; call_id: string; tool_name: string; arguments: string }
  | { type: 'tool_result'; call_id: string; tool_name: string; content: string; is_error: boolean }
  | { type: 'status_update'; message: string }
  | { type: 'error'; code: string; message: string }
  | { type: 'user_query'; query_id: string; message: string; options: string[]; allow_other: boolean }
  | { type: 'spawn_request'; call_id: string; subagent_type: string; description: string; prompt: string }
  | { type: 'image_block'; path: string; mime_type: string; remote_url: string | null }
  | { type: 'image_error'; reason: string }
  | { type: 'done' }
  | { type: 'game_preview_open'; path?: string | null }
  | { type: 'capture_game_preview'; request_id: string }

// ── Subagent UI state (frontend-side, derived from wire events) ──

export type SubagentStatus = 'pending' | 'running' | 'done' | 'error'

export interface SubagentState {
  agentName: string
  status: SubagentStatus
  messages: Message[]
  streamingText: string
  usage: {
    inputTokens: number
    outputTokens: number
    toolCalls: number
  }
  associatedCallId: string | null
  taskPrompt: string
  result: string | null
  isError: boolean
}
