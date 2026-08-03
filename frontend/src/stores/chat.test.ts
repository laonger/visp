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

describe('chat store association (3b)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('binds a matching unbound tool_call on sub-agent first event', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "fix the bug"}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    expect(store.agentCallBindings.get('call_1')).toBe(SUB_SESSION)
    expect(store.subagents.get(SUB_SESSION)!.associatedCallId).toBe('call_1')
  })

  it('does not re-associate on subsequent sub-agent events (idempotent)', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "a"}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'y' }))
    expect(store.agentCallBindings.get('call_1')).toBe(SUB_SESSION)
    expect(store.subagents.get(SUB_SESSION)!.associatedCallId).toBe('call_1')
    expect(store.subagents.get(SUB_SESSION)!.taskPrompt).toBe('a')
  })

  it('binds the nearest unbound matching tool_call', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "first"}',
      }),
    )
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_2',
        tool_name: 'coder',
        arguments: '{"prompt": "second"}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    expect(store.agentCallBindings.get('call_2')).toBe(SUB_SESSION)
    expect(store.agentCallBindings.get('call_1')).toBeUndefined()
    expect(store.subagents.get(SUB_SESSION)!.taskPrompt).toBe('second')
  })

  it('safely skips association when no matching tool_call exists', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    const sub = store.subagents.get(SUB_SESSION)
    expect(sub).toBeDefined()
    expect(sub!.associatedCallId).toBeNull()
    expect(store.agentCallBindings.size).toBe(0)
  })

  it('extracts taskPrompt from tool_call arguments.prompt', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "implement the thing", "other": 1}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    expect(store.subagents.get(SUB_SESSION)!.taskPrompt).toBe('implement the thing')
  })
})

describe('chat store streamingText bucketing (3c)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('appends main-agent text_delta to the main streamingText', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'text_delta', delta: 'Hello ' }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'text_delta', delta: 'world' }))
    expect(store.streamingText).toBe('Hello world')
    expect(store.streamingAgentName).toBe('main')
  })

  it('appends sub-agent text_delta to the subagent streamingText only', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'text_delta', delta: 'thinking...' }))
    expect(store.streamingText).toBe('')
    expect(store.subagents.get(SUB_SESSION)!.streamingText).toBe('thinking...')
  })

  it('settles sub-agent streamingText into a message on done', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'text_delta', delta: 'result text' }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'done' }))
    const sub = store.subagents.get(SUB_SESSION)!
    expect(sub.streamingText).toBe('')
    const last = sub.messages[sub.messages.length - 1]
    expect(last).toMatchObject({ type: 'assistant', content: 'result text', agentName: 'coder' })
    expect(store.streamingText).toBe('')
  })
})
