import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from './chat'
import type { SerializableAgentEvent, SerializableEvent } from '../api/types'

describe('chat store subagent state', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('subagents starts as empty Map', () => {
    const store = useChatStore()
    expect(store.subagents.size).toBe(0)
  })

  it('agentCallBindings starts as empty Map', () => {
    const store = useChatStore()
    expect(store.agentCallBindings.size).toBe(0)
  })

  it('activeSubagentId starts as null', () => {
    const store = useChatStore()
    expect(store.activeSubagentId).toBeNull()
  })
})

const MAIN_SESSION = 'main-session-id'
const SUB_SESSION = 'sub-session-id'

function makeEvent(
  sessionId: string,
  parentSessionId: string | null,
  agentName: string,
  event: SerializableEvent,
): SerializableAgentEvent {
  return {
    session_id: sessionId,
    agent_name: agentName,
    parent_session_id: parentSessionId,
    parent_session_name: parentSessionId ? 'main' : null,
    event,
  }
}

describe('chat store event routing (3a)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('routes main-agent events into the main messages flow', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'status_update', message: 'hello' }))
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]).toMatchObject({ type: 'status', content: 'hello' })
    expect(store.subagents.size).toBe(0)
  })

  it('routes sub-agent events into the subagent flow', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'working' }))
    expect(store.messages).toHaveLength(0)
    const sub = store.subagents.get(SUB_SESSION)
    expect(sub).toBeDefined()
    expect(sub!.messages).toHaveLength(1)
    expect(sub!.messages[0]).toMatchObject({ type: 'status', content: 'working' })
  })

  it('creates a running subagent entry on first event', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    const sub = store.subagents.get(SUB_SESSION)
    expect(sub).toBeDefined()
    expect(sub!.status).toBe('running')
    expect(sub!.agentName).toBe('coder')
  })

  it('ignores events from unrelated sessions', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent('other-session', 'some-other-parent', 'main', { type: 'status_update', message: 'x' }),
    )
    expect(store.messages).toHaveLength(0)
    expect(store.subagents.size).toBe(0)
  })
})
