import type { SessionDto, HealthDto, CreateSessionBody } from './types'

const API_BASE = '/api'

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    ...init,
    headers: {
      'Content-Type': 'application/json',
      ...init?.headers,
    },
  })
  if (!res.ok) {
    const text = await res.text()
    throw new Error(`HTTP ${res.status}: ${text}`)
  }
  return res.json()
}

export async function fetchHealth(): Promise<HealthDto> {
  return request<HealthDto>('/health')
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

export async function deleteSession(id: string): Promise<void> {
  await request<void>(`/sessions/${id}`, { method: 'DELETE' })
}
