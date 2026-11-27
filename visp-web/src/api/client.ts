import type { SessionDto, HealthDto, CreateSessionBody, MessageDto, ChildSessionDto, PublishResult, ProjectFilesResult, ClientVersionDto } from './types'
import { getApiBase } from './config'

export class ApiError extends Error {
  status: number

  constructor(status: number, message: string) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`${getApiBase()}${path}`, {
    ...init,
    headers: {
      'Content-Type': 'application/json',
      ...init?.headers,
    },
  })
  if (!res.ok) {
    const text = await res.text()
    throw new ApiError(res.status, `HTTP ${res.status}: ${text}`)
  }
  return res.json()
}

export async function fetchHealth(): Promise<HealthDto> {
  return request<HealthDto>('/health')
}

export async function fetchClientVersion(): Promise<ClientVersionDto> {
  return request<ClientVersionDto>('/client-version/latest')
}

export async function fetchSessions(): Promise<SessionDto[]> {
  return request<SessionDto[]>('/sessions')
}

export async function createSession(body: CreateSessionBody): Promise<SessionDto> {
  return request<SessionDto>('/sessions', {
    method: 'POST',
    body: JSON.stringify(body),
  })
}

export async function fetchSession(id: string): Promise<SessionDto> {
  return request<SessionDto>(`/sessions/${id}`)
}

export async function fetchSessionMessages(id: string): Promise<MessageDto[]> {
  return request<MessageDto[]>(`/sessions/${id}/messages`)
}

export async function fetchChildSessions(id: string): Promise<ChildSessionDto[]> {
  return request<ChildSessionDto[]>(`/sessions/${id}/children`)
}

export async function uploadImage(sessionId: string, file: File): Promise<{ path: string }> {
  const formData = new FormData()
  formData.append('file', file)
  const res = await fetch(`${getApiBase()}/sessions/${sessionId}/images`, {
    method: 'POST',
    body: formData,
  })
  if (!res.ok) {
    const text = await res.text().catch(() => res.statusText)
    throw new Error(`Upload failed: ${text}`)
  }
  return res.json()
}

export async function publishGame(
  sessionId: string,
  gameName: string,
  coverFile?: File,
): Promise<PublishResult> {
  const formData = new FormData()
  formData.append('game_name', gameName)
  if (coverFile) formData.append('cover', coverFile)
  const res = await fetch(`${getApiBase()}/sessions/${sessionId}/publish`, {
    method: 'POST',
    body: formData,
  })
  if (!res.ok) {
    const text = await res.text().catch(() => res.statusText)
    throw new ApiError(res.status, `HTTP ${res.status}: ${text}`)
  }
  return res.json()
}

export async function deleteSession(id: string): Promise<void> {
  await request<void>(`/sessions/${id}`, { method: 'DELETE' })
}

// ── Directory browsing ──

export interface DirEntry {
  name: string
  path: string
  is_dir: boolean
}

export interface BrowseResult {
  current: string
  parent: string | null
  entries: DirEntry[]
}

export async function browseDirs(path?: string): Promise<BrowseResult> {
  const query = path ? `?path=${encodeURIComponent(path)}` : ''
  return request<BrowseResult>(`/browse${query}`)
}

export async function fetchProjectFiles(sessionId: string, relPath?: string): Promise<ProjectFilesResult> {
  const query = relPath ? `?path=${encodeURIComponent(relPath)}` : ''
  return request<ProjectFilesResult>(`/sessions/${sessionId}/files${query}`)
}
