import { createPinia, setActivePinia } from 'pinia'
import { useChatStore, registerWsSender } from './chat'
import type { SerializableAgentEvent, SerializableEvent } from '../api/types'

const { fetchChildSessionsMock, uploadImageMock } = vi.hoisted(() => ({
  fetchChildSessionsMock: vi.fn(),
  uploadImageMock: vi.fn(),
}))

vi.mock('../api/client', () => ({
  fetchChildSessions: fetchChildSessionsMock,
  uploadImage: uploadImageMock,
}))

const { captureFrameMock } = vi.hoisted(() => ({
  captureFrameMock: vi.fn(),
}))

vi.mock('../utils/captureFrame', () => ({
  captureFrame: captureFrameMock,
}))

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

  it('projectPath starts as null', () => {
    const store = useChatStore()
    expect(store.projectPath).toBeNull()
  })

  it('setProjectPath(path) sets projectPath', () => {
    const store = useChatStore()
    store.setProjectPath('/proj/alpha')
    expect(store.projectPath).toBe('/proj/alpha')
  })

  it('setProjectPath(null) clears projectPath', () => {
    const store = useChatStore()
    store.setProjectPath('/proj/alpha')
    store.setProjectPath(null)
    expect(store.projectPath).toBeNull()
  })

  it('reset() clears projectPath', () => {
    const store = useChatStore()
    store.setProjectPath('/proj/alpha')
    store.reset()
    expect(store.projectPath).toBeNull()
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
    expect(sub.status).toBe('done')
    expect(sub.result).toBe('result text')
    const last = sub.messages[sub.messages.length - 1]
    expect(last).toMatchObject({ type: 'assistant', content: 'result text', agentName: 'coder' })
    expect(store.streamingText).toBe('')
  })

  it('surfaces sub-agent tool approval queries in the main composer', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(SUB_SESSION, MAIN_SESSION, 'fixer', {
        type: 'user_query',
        query_id: 'approval-1',
        message: 'Allow tool: bash(...) ?',
        options: [],
        allow_other: false,
      }),
    )

    expect(store.pendingQuery).toEqual({
      queryId: 'approval-1',
      message: 'Allow tool: bash(...) ?',
      options: [],
      allowOther: false,
    })
    expect(store.subagents.get(SUB_SESSION)!.messages.at(-1)).toMatchObject({
      type: 'user_query',
      queryId: 'approval-1',
      answered: false,
    })

    store.answerQuery('approval-1', 0)
    expect(store.pendingQuery).toBeNull()
    expect(store.subagents.get(SUB_SESSION)!.messages.at(-1)).toMatchObject({
      type: 'user_query',
      queryId: 'approval-1',
      answered: true,
      selectedIndex: 0,
    })
  })
})

function usageInfo(input: number, output: number, toolCalls: number) {
  return {
    type: 'usage_info' as const,
    input_tokens: input,
    output_tokens: output,
    tool_calls: toolCalls,
    cache_creation_input_tokens: 0,
    cache_read_input_tokens: 0,
  }
}

describe('chat store usage bucketing and tool_result sync (3d)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  function setupBoundSubagent(store: ReturnType<typeof useChatStore>): void {
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "x"}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
  }

  it('accumulates main-agent usage_info into the main usage', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', usageInfo(10, 20, 1)))
    expect(store.usage).toEqual({ inputTokens: 10, outputTokens: 20, toolCalls: 1 })
  })

  it('accumulates sub-agent usage_info into the subagent usage only', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', usageInfo(5, 7, 2)))
    expect(store.usage).toEqual({ inputTokens: 0, outputTokens: 0, toolCalls: 0 })
    expect(store.subagents.get(SUB_SESSION)!.usage).toEqual({ inputTokens: 5, outputTokens: 7, toolCalls: 2 })
  })

  it('marks subagent done on non-error tool_result', () => {
    const store = useChatStore()
    setupBoundSubagent(store)
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_result',
        call_id: 'call_1',
        tool_name: 'coder',
        content: 'all good',
        is_error: false,
      }),
    )
    const sub = store.subagents.get(SUB_SESSION)!
    expect(sub.status).toBe('done')
    expect(sub.result).toBe('all good')
    expect(sub.isError).toBe(false)
  })

  it('marks subagent error on error tool_result', () => {
    const store = useChatStore()
    setupBoundSubagent(store)
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_result',
        call_id: 'call_1',
        tool_name: 'coder',
        content: 'failed',
        is_error: true,
      }),
    )
    const sub = store.subagents.get(SUB_SESSION)!
    expect(sub.status).toBe('error')
    expect(sub.result).toBe('failed')
    expect(sub.isError).toBe(true)
  })

  it('stores tool_result content into subagent result', () => {
    const store = useChatStore()
    setupBoundSubagent(store)
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_result',
        call_id: 'call_1',
        tool_name: 'coder',
        content: 'final output',
        is_error: false,
      }),
    )
    expect(store.subagents.get(SUB_SESSION)!.result).toBe('final output')
  })
})

describe('chat store activeSubagentId management (3e)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('setActiveSubagent(id) sets activeSubagentId', () => {
    const store = useChatStore()
    store.setActiveSubagent(SUB_SESSION)
    expect(store.activeSubagentId).toBe(SUB_SESSION)
  })

  it('setActiveSubagent(null) clears activeSubagentId', () => {
    const store = useChatStore()
    store.setActiveSubagent(SUB_SESSION)
    store.setActiveSubagent(null)
    expect(store.activeSubagentId).toBeNull()
  })

  it('reset() clears subagents, agentCallBindings and activeSubagentId', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(
      makeEvent(MAIN_SESSION, null, 'main', {
        type: 'tool_call',
        call_id: 'call_1',
        tool_name: 'coder',
        arguments: '{"prompt": "x"}',
      }),
    )
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'status_update', message: 'x' }))
    store.setActiveSubagent(SUB_SESSION)
    store.reset()
    expect(store.subagents.size).toBe(0)
    expect(store.agentCallBindings.size).toBe(0)
    expect(store.activeSubagentId).toBeNull()
  })
})

describe('chat store loadHistory (session restore)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('populates toolCalls map from tool_call messages', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'read_file', arguments: '{"path":"foo.rs"}' },
        ]),
      },
    ])
    expect(store.toolCalls.size).toBe(1)
    const tc = store.toolCalls.get('call_1')
    expect(tc).toBeDefined()
    expect(tc!.toolName).toBe('read_file')
    expect(tc!.arguments).toBe('{"path":"foo.rs"}')
  })

  it('pairs tool_result with its tool_call to set result and isError', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'read_file', arguments: '{"path":"foo.rs"}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'file contents here',
        tool_call_id: 'call_1',
        tool_result_is_error: false,
      },
    ])
    const tc = store.toolCalls.get('call_1')
    expect(tc!.result).toBe('file contents here')
    expect(tc!.isError).toBe(false)

    // tool_call message should have toolName and arguments set
    const callMsg = store.messages.find((m) => m.type === 'tool_call')
    expect(callMsg!.toolName).toBe('read_file')
    expect(callMsg!.callId).toBe('call_1')
    expect(callMsg!.content).toBe('{"path":"foo.rs"}')
  })

  it('marks tool_result as error when tool_result_is_error is true', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'write_file', arguments: '{}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'permission denied',
        tool_call_id: 'call_1',
        tool_result_is_error: true,
      },
    ])
    const tc = store.toolCalls.get('call_1')
    expect(tc!.result).toBe('permission denied')
    expect(tc!.isError).toBe(true)
  })

  it('handles missing tool_calls field gracefully', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: 'raw content',
      },
    ])
    // No crash, message still created
    expect(store.messages).toHaveLength(1)
    expect(store.toolCalls.size).toBe(0)
  })

  it('handles malformed tool_calls JSON gracefully', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: 'fallback content',
        tool_calls: 'not valid json',
      },
    ])
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]!.content).toBe('fallback content')
    expect(store.toolCalls.size).toBe(0)
  })

  it('filters out tool_result from visible messages', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'read_file', arguments: '{}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'result',
        tool_call_id: 'call_1',
      },
    ])
    // tool_result is folded into tool_call block, not shown as standalone
    const visible = store.messages.filter((m) => m.type !== 'tool_result')
    expect(visible).toHaveLength(1)
    expect(visible[0]!.type).toBe('tool_call')
  })

  it('detects agent calls and creates agentCallBindings + subagents', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'explorer', arguments: '{"prompt":"find all TODOs"}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'found 3 TODOs',
        tool_call_id: 'call_1',
      },
    ])
    // agentCallBindings maps call_id -> synthetic sub-session ID
    expect(store.agentCallBindings.get('call_1')).toBe('history-call_1')

    const sub = store.subagents.get('history-call_1')
    expect(sub).toBeDefined()
    expect(sub!.agentName).toBe('explorer')
    expect(sub!.status).toBe('done')
    expect(sub!.taskPrompt).toBe('find all TODOs')
    expect(sub!.result).toBe('found 3 TODOs')
    expect(sub!.isError).toBe(false)
  })

  it('agent call with error result sets status to error', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'fixer', arguments: '{"prompt":"fix the bug"}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'compilation failed',
        tool_call_id: 'call_1',
        tool_result_is_error: true,
      },
    ])
    const sub = store.subagents.get('history-call_1')
    expect(sub!.status).toBe('error')
    expect(sub!.isError).toBe(true)
    expect(sub!.result).toBe('compilation failed')
  })

  it('does not treat non-agent tool calls as agent calls', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'read_file', arguments: '{"path":"foo.rs"}' },
        ]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'file contents',
        tool_call_id: 'call_1',
      },
    ])
    expect(store.agentCallBindings.size).toBe(0)
    expect(store.subagents.size).toBe(0)
  })

  it('does not treat agent-named calls without prompt as agent calls', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([
          { id: 'call_1', name: 'explorer', arguments: '{"not_prompt":"something"}' },
        ]),
      },
    ])
    expect(store.agentCallBindings.size).toBe(0)
    expect(store.subagents.size).toBe(0)
  })

  it('splits <image: path> markers in assistant history into image messages', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: 'Here is the image: <image: /project/.visp/images/test.png>',
      },
    ])
    expect(store.messages).toHaveLength(2)
    expect(store.messages[0]!.type).toBe('assistant')
    expect(store.messages[0]!.content).toBe('Here is the image: ')
    expect(store.messages[1]!.type).toBe('image')
    expect(store.messages[1]!.imagePath).toBe('/project/.visp/images/test.png')
  })

  it('splits <image: | url> markers with remote URL only', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: '<image: | https://example.com/img.png>',
      },
    ])
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]!.type).toBe('image')
    expect(store.messages[0]!.imageRemoteUrl).toBe('https://example.com/img.png')
    expect(store.messages[0]!.imagePath).toBeUndefined()
  })

  it('splits <image: path | url> markers with both path and url', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: 'Before <image: /local/path.png | https://cdn.example.com/img.png> After',
      },
    ])
    expect(store.messages).toHaveLength(3)
    expect(store.messages[0]!.type).toBe('assistant')
    expect(store.messages[0]!.content).toBe('Before ')
    expect(store.messages[1]!.type).toBe('image')
    expect(store.messages[1]!.imagePath).toBe('/local/path.png')
    expect(store.messages[1]!.imageRemoteUrl).toBe('https://cdn.example.com/img.png')
    expect(store.messages[2]!.type).toBe('assistant')
    expect(store.messages[2]!.content).toBe(' After')
  })

  it('splits <image: path> markers in tool_result history into image messages', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'painted\n<image: /project/.visp/images/gen.png>',
        tool_call_id: 'call_1',
      },
    ])
    const images = store.messages.filter((m) => m.type === 'image')
    expect(images).toHaveLength(1)
    expect(images[0]!.imagePath).toBe('/project/.visp/images/gen.png')
    // image message exists independently of the tool_result text segment
    expect(store.messages.some((m) => m.type === 'image')).toBe(true)
  })

  it('splits <image: | url> markers in tool_result history with remote URL only', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'tool',
        kind: 'tool_result',
        content: '<image: | https://example.com/img.png>',
        tool_call_id: 'call_1',
      },
    ])
    const images = store.messages.filter((m) => m.type === 'image')
    expect(images).toHaveLength(1)
    expect(images[0]!.imageRemoteUrl).toBe('https://example.com/img.png')
    expect(images[0]!.imagePath).toBeUndefined()
  })

  it('splits <image: path | url> markers in tool_result history with both path and url', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'Before <image: /local/path.png | https://cdn.example.com/img.png> After',
        tool_call_id: 'call_1',
      },
    ])
    const images = store.messages.filter((m) => m.type === 'image')
    expect(images).toHaveLength(1)
    expect(images[0]!.imagePath).toBe('/local/path.png')
    expect(images[0]!.imageRemoteUrl).toBe('https://cdn.example.com/img.png')
  })

  it('keeps tool_result without image markers unchanged', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'tool_call',
        content: '',
        tool_calls: JSON.stringify([{ id: 'call_1', name: 'read_file', arguments: '{}' }]),
      },
      {
        role: 'tool',
        kind: 'tool_result',
        content: 'plain result text',
        tool_call_id: 'call_1',
      },
    ])
    expect(store.messages.filter((m) => m.type === 'image')).toHaveLength(0)
    const tr = store.messages.find((m) => m.type === 'tool_result')
    expect(tr).toBeDefined()
    expect(tr!.content).toBe('plain result text')
    expect(tr!.callId).toBe('call_1')
    expect(store.toolCalls.get('call_1')!.result).toBe('plain result text')
  })

  it('splits <image: path> markers in child session tool_result messages', async () => {
    fetchChildSessionsMock.mockResolvedValue([
      {
        session_id: 'child-1',
        agent_name: 'painter',
        messages: [
          {
            role: 'assistant',
            kind: 'tool_call',
            content: '',
            tool_calls: JSON.stringify([{ id: 'c_call_1', name: 'paint', arguments: '{}' }]),
          },
          {
            role: 'tool',
            kind: 'tool_result',
            content: 'painted\n<image: /project/.visp/images/gen.png>',
            tool_call_id: 'c_call_1',
          },
        ],
      },
    ])
    const store = useChatStore()
    await store.loadChildSessions('main-session')
    const sub = store.subagents.get('child-1')
    expect(sub).toBeDefined()
    const images = sub!.messages.filter((m) => m.type === 'image')
    expect(images).toHaveLength(1)
    expect(images[0]!.imagePath).toBe('/project/.visp/images/gen.png')
  })

  it('handles image_error events in real-time', () => {
    const store = useChatStore()
    store.handleEvent({
      session_id: 's1',
      agent_name: 'default',
      parent_session_id: null,
      parent_session_name: null,
      event: { type: 'image_error', reason: 'base64 decode failed' },
    })
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]!.type).toBe('error')
    expect(store.messages[0]!.content).toBe('[图片加载失败: base64 decode failed]')
  })

  it('handles image_block events in real-time', () => {
    const store = useChatStore()
    store.currentSessionId = 's1'
    store.handleEvent({
      session_id: 's1',
      agent_name: 'default',
      parent_session_id: null,
      parent_session_name: null,
      event: {
        type: 'image_block',
        path: '/project/.visp/images/test.png',
        mime_type: 'image/png',
        remote_url: null,
      },
    })
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]!.type).toBe('image')
    expect(store.messages[0]!.imagePath).toBe('/project/.visp/images/test.png')
    expect(store.messages[0]!.imageMimeType).toBe('image/png')
  })

  it('restores image messages from images_json', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: 'Here are the images',
        images_json: JSON.stringify([
          { path: '/project/.visp/images/a.png', base64: 'AAAA', mime_type: 'image/png' },
          { path: '/project/.visp/images/b.jpg', base64: 'BBBB', mime_type: 'image/jpeg' },
        ]),
      },
    ])
    // 顺序：主消息 → 其图片（紧跟其后）
    expect(store.messages).toHaveLength(3)
    expect(store.messages[0]!.type).toBe('assistant')
    expect(store.messages[0]!.content).toBe('Here are the images')
    expect(store.messages[1]!.type).toBe('image')
    expect(store.messages[1]!.imagePath).toBe('/project/.visp/images/a.png')
    expect(store.messages[1]!.imageMimeType).toBe('image/png')
    expect(store.messages[2]!.type).toBe('image')
    expect(store.messages[2]!.imagePath).toBe('/project/.visp/images/b.jpg')
    expect(store.messages[2]!.imageMimeType).toBe('image/jpeg')
  })

  it('marks restored image messages from user messages with fromUser', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'user',
        kind: 'user',
        content: 'Here is my screenshot',
        images_json: JSON.stringify([
          { path: '/project/.visp/images/screenshot.png', base64: 'AAAA', mime_type: 'image/png' },
        ]),
      },
    ])
    const img = store.messages.find((m) => m.type === 'image')
    expect(img).toBeDefined()
    expect(img!.imagePath).toBe('/project/.visp/images/screenshot.png')
    expect(img!.fromUser).toBe(true)
  })

  it('does not create image messages without images_json', () => {
    const store = useChatStore()
    store.loadHistory([
      { role: 'user', kind: 'user', content: 'plain text' },
      { role: 'assistant', kind: 'text', content: 'plain reply' },
    ])
    expect(store.messages.filter((m) => m.type === 'image')).toHaveLength(0)
    expect(store.messages).toHaveLength(2)
  })

  it('ignores malformed images_json without throwing', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: 'text',
        images_json: 'not valid json',
      },
    ])
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]!.type).toBe('assistant')
    expect(store.messages[0]!.content).toBe('text')
  })

  it('parses [USER_QUERY] markers in assistant history into answered user_query messages', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: '[USER_QUERY]计划是否通过？\n- 通过\n- 不通过[/USER_QUERY]',
      },
    ])
    expect(store.messages).toHaveLength(1)
    const msg = store.messages[0]!
    expect(msg.type).toBe('user_query')
    expect(msg.content).toBe('计划是否通过？')
    expect(msg.options).toEqual(['通过', '不通过'])
    expect(msg.answered).toBe(true)
    expect(msg.queryId).toBeUndefined()
  })

  it('keeps text around the marker as a separate assistant message', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: '先给出总结\n[USER_QUERY]继续吗？\n- 继续\n- 停止[/USER_QUERY]\n然后收尾',
      },
    ])
    expect(store.messages).toHaveLength(2)
    expect(store.messages[0]).toMatchObject({ type: 'assistant', content: '先给出总结\n\n然后收尾' })
    expect(store.messages[1]).toMatchObject({
      type: 'user_query',
      content: '继续吗？',
      options: ['继续', '停止'],
      answered: true,
    })
  })

  it('keeps plain text messages as normal assistant messages (no marker)', () => {
    const store = useChatStore()
    store.loadHistory([{ role: 'assistant', kind: 'text', content: '普通回复，不含标记' }])
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]).toMatchObject({ type: 'assistant', content: '普通回复，不含标记' })
  })

  it('parses allow_other=true in the marker header', () => {
    const store = useChatStore()
    store.loadHistory([
      {
        role: 'assistant',
        kind: 'text',
        content: '[USER_QUERY allow_other=true]有什么补充？\n- 无\n- 有[/USER_QUERY]',
      },
    ])
    const msg = store.messages.find((m) => m.type === 'user_query')!
    expect(msg.allowOther).toBe(true)
    expect(msg.content).toBe('有什么补充？')
    expect(msg.options).toEqual(['无', '有'])
    expect(msg.answered).toBe(true)
  })

  it('restored user_query markers do not set pendingQuery (read-only)', () => {
    const store = useChatStore()
    store.loadHistory([
      { role: 'assistant', kind: 'text', content: '[USER_QUERY]确认？\n- 是\n- 否[/USER_QUERY]' },
    ])
    expect(store.pendingQuery).toBeNull()
  })

  it('keeps raw text as assistant message when marker is malformed', () => {
    const store = useChatStore()
    store.loadHistory([
      { role: 'assistant', kind: 'text', content: '提到 [USER_QUERY 但没有闭合' },
    ])
    expect(store.messages).toHaveLength(1)
    expect(store.messages[0]).toMatchObject({ type: 'assistant', content: '提到 [USER_QUERY 但没有闭合' })
  })
})

describe('chat store user query inline (user_query)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  function makeUserQueryEvent(queryId: string) {
    return makeEvent(MAIN_SESSION, null, 'main', {
      type: 'user_query',
      query_id: queryId,
      message: 'Continue?',
      options: ['Yes', 'No'],
      allow_other: true,
    })
  }

  it('user_query 事件 push 一条未答态 user_query 消息并设置 pendingQuery', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeUserQueryEvent('q1'))

    expect(store.pendingQuery).toMatchObject({
      queryId: 'q1',
      message: 'Continue?',
      options: ['Yes', 'No'],
      allowOther: true,
    })

    const msg = store.messages.find((m) => m.type === 'user_query')
    expect(msg).toBeDefined()
    expect(msg!.content).toBe('Continue?')
    expect(msg!.options).toEqual(['Yes', 'No'])
    expect(msg!.allowOther).toBe(true)
    expect(msg!.queryId).toBe('q1')
    expect(msg!.answered).toBe(false)
  })

  it('answerQuery(queryId, index) 标记消息已答并清空 pendingQuery', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeUserQueryEvent('q1'))

    store.answerQuery('q1', 1)

    const msg = store.messages.find((m) => m.type === 'user_query')!
    expect(msg.answered).toBe(true)
    expect(msg.selectedIndex).toBe(1)
    expect(store.pendingQuery).toBeNull()
  })

  it('answerQuery 自定义文本（selectedIndex=-1）设置 customText', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeUserQueryEvent('q1'))

    store.answerQuery('q1', -1, 'custom text')

    const msg = store.messages.find((m) => m.type === 'user_query')!
    expect(msg.answered).toBe(true)
    expect(msg.selectedIndex).toBe(-1)
    expect(msg.customText).toBe('custom text')
  })

  it('answerQuery 对不存在 queryId 不崩溃且不改动消息', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeUserQueryEvent('q1'))
    const before = store.messages.length

    expect(() => store.answerQuery('nonexistent', 0)).not.toThrow()
    expect(store.messages.length).toBe(before)

    const msg = store.messages.find((m) => m.type === 'user_query')!
    expect(msg.answered).toBe(false)
  })
})

describe('chat store thinking block separation', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('thinking followed by response then another thinking creates separate blocks', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    // 事件流：thinking(A) → 回复1 → thinking(B) → 回复2 → done
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'thinking A' },
    }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'text_delta', delta: 'response 1' }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'thinking B' },
    }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'text_delta', delta: 'response 2' }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', { type: 'done' }))

    const thinking = store.messages.filter((m) => m.type === 'thinking')
    const assistant = store.messages.filter((m) => m.type === 'assistant')
    // 两个 thinking 分开
    expect(thinking.length).toBe(2)
    expect(thinking[0].content).toBe('thinking A')
    expect(thinking[1].content).toBe('thinking B')
    // 两条 response 分开（不要合并成一条）
    expect(assistant.length).toBe(2)
    expect(assistant[0].content).toBe('response 1')
    expect(assistant[1].content).toBe('response 2')
  })

  it('streaming thinking snapshots of the same block still overwrite in place', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    // 同一块 thinking 的多个全量快照（中间无 response）
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'partial' },
    }))
    store.handleEvent(makeEvent(MAIN_SESSION, null, 'main', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'partial longer' },
    }))
    const thinking = store.messages.filter((m) => m.type === 'thinking')
    expect(thinking.length).toBe(1)
    expect(thinking[0].content).toBe('partial longer')
  })

  it('sub-agent thinking and response are separated too', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'sub think A' },
    }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'text_delta', delta: 'sub response 1' }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', {
      type: 'thinking_block',
      content: { type: 'thinking', thinking: 'sub think B' },
    }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'text_delta', delta: 'sub response 2' }))
    store.handleEvent(makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', { type: 'done' }))

    const sub = store.subagents.get(SUB_SESSION)!
    const thinking = sub.messages.filter((m) => m.type === 'thinking')
    const assistant = sub.messages.filter((m) => m.type === 'assistant')
    expect(thinking.length).toBe(2)
    expect(thinking[0].content).toBe('sub think A')
    expect(thinking[1].content).toBe('sub think B')
    expect(assistant.length).toBe(2)
    expect(assistant[0].content).toBe('sub response 1')
    expect(assistant[1].content).toBe('sub response 2')
  })
})

describe('chat store capture_game_preview handler', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    fetchChildSessionsMock.mockReset()
    uploadImageMock.mockReset()
    captureFrameMock.mockReset()
    registerWsSender(null)
    // dataURLToFile 依赖全局 fetch 把 dataURL 转 Blob
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ blob: async () => new Blob(['x'], { type: 'image/png' }) }) as unknown as typeof fetch,
    )
  })

  afterEach(() => {
    vi.unstubAllGlobals()
    vi.useRealTimers()
  })

  function makeCaptureEvent(requestId: string) {
    return makeEvent(MAIN_SESSION, null, 'main', {
      type: 'capture_game_preview',
      request_id: requestId,
    })
  }

  function makeFakeIframe() {
    return { contentWindow: {} } as unknown as HTMLIFrameElement
  }

  it('capture_game_preview → 打开抽屉 → captureFrame → uploadImage → 回 capture_response', async () => {
    const sender = vi.fn()
    registerWsSender(sender)
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.previewIframeEl = makeFakeIframe()
    captureFrameMock.mockResolvedValue({ dataUrl: 'data:image/png;base64,AAA' })
    uploadImageMock.mockResolvedValue({ path: '/proj/.visp/images/screenshot_req-1.png' })

    store.handleEvent(makeCaptureEvent('req-1'))
    await vi.waitFor(() => expect(sender).toHaveBeenCalled())

    expect(store.gamePreviewOpen).toBe(true)
    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    expect(uploadImageMock).toHaveBeenCalledTimes(1)
    const file = uploadImageMock.mock.calls[0]![1] as File
    expect(file.name).toBe('screenshot_req-1.png')
    expect(sender).toHaveBeenCalledWith({
      type: 'capture_response',
      request_id: 'req-1',
      path: '/proj/.visp/images/screenshot_req-1.png',
    })
  })

  it('iframe 未就绪：轮询等待后截图（延迟设置 previewIframeEl）', async () => {
    vi.useFakeTimers()
    const sender = vi.fn()
    registerWsSender(sender)
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    captureFrameMock.mockResolvedValue({ dataUrl: 'data:image/png;base64,AAA' })
    uploadImageMock.mockResolvedValue({ path: '/proj/.visp/images/screenshot_req-2.png' })

    store.handleEvent(makeCaptureEvent('req-2'))

    // 前 300ms iframe 还没出现：轮询中，不截图
    await vi.advanceTimersByTimeAsync(300)
    expect(captureFrameMock).not.toHaveBeenCalled()

    // iframe 出现 → 下一个轮询 tick 开始截图
    store.previewIframeEl = makeFakeIframe()
    await vi.advanceTimersByTimeAsync(100)

    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    expect(sender).toHaveBeenCalledWith({
      type: 'capture_response',
      request_id: 'req-2',
      path: '/proj/.visp/images/screenshot_req-2.png',
    })
  })

  it('截图失败：发空 path + 失败原因（不上传、不成功路径）', async () => {
    const sender = vi.fn()
    registerWsSender(sender)
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.previewIframeEl = makeFakeIframe()
    captureFrameMock.mockResolvedValue({ error: 'timeout' })

    store.handleEvent(makeCaptureEvent('req-3'))
    await vi.waitFor(() => expect(sender).toHaveBeenCalled())

    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    expect(uploadImageMock).not.toHaveBeenCalled()
    expect(sender).toHaveBeenCalledWith({
      type: 'capture_response',
      request_id: 'req-3',
      path: '',
      error: '截图失败: timeout',
    })
  })

  it('子会话（subagent）发起的 capture_game_preview 也应被处理（不被丢弃）', async () => {
    const sender = vi.fn()
    registerWsSender(sender)
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.previewIframeEl = makeFakeIframe()
    captureFrameMock.mockResolvedValue({ dataUrl: 'data:image/png;base64,AAA' })
    uploadImageMock.mockResolvedValue({ path: '/proj/.visp/images/screenshot_sub.png' })

    // 子会话事件：session_id=SUB_SESSION，parent_session_id=MAIN_SESSION
    store.handleEvent(
      makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', {
        type: 'capture_game_preview',
        request_id: 'req-sub',
      }),
    )
    await vi.waitFor(() => expect(sender).toHaveBeenCalled())

    expect(store.gamePreviewOpen).toBe(true)
    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    expect(uploadImageMock).toHaveBeenCalledTimes(1)
    expect(sender).toHaveBeenCalledWith({
      type: 'capture_response',
      request_id: 'req-sub',
      path: '/proj/.visp/images/screenshot_sub.png',
    })
  })

  it('子会话（subagent）发起的 game_preview_open 应打开抽屉并设置路径', () => {
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION

    store.handleEvent(
      makeEvent(SUB_SESSION, MAIN_SESSION, 'coder', {
        type: 'game_preview_open',
        path: 'test/test.html',
      }),
    )

    expect(store.gamePreviewOpen).toBe(true)
    expect(store.previewPath).toBe('test/test.html')
  })

  it('后台会话（parent 非当前 mainId）发起的 capture_game_preview 也应被处理（不被丢弃）', async () => {
    const sender = vi.fn()
    registerWsSender(sender)
    const store = useChatStore()
    store.currentSessionId = MAIN_SESSION
    store.previewIframeEl = makeFakeIframe()
    captureFrameMock.mockResolvedValue({ dataUrl: 'data:image/png;base64,AAA' })
    uploadImageMock.mockResolvedValue({ path: '/proj/.visp/images/screenshot_bg.png' })

    // 后台会话：parent_session_id 是另一个主会话（非当前 MAIN_SESSION）
    const BG_SESSION = 'bg-main-session'
    store.handleEvent(
      makeEvent(SUB_SESSION, BG_SESSION, 'coder', {
        type: 'capture_game_preview',
        request_id: 'req-bg',
      }),
    )
    await vi.waitFor(() => expect(sender).toHaveBeenCalled())

    expect(store.gamePreviewOpen).toBe(true)
    expect(captureFrameMock).toHaveBeenCalledTimes(1)
    expect(uploadImageMock).toHaveBeenCalledTimes(1)
    expect(sender).toHaveBeenCalledWith({
      type: 'capture_response',
      request_id: 'req-bg',
      path: '/proj/.visp/images/screenshot_bg.png',
    })
  })
})

describe('chat store background session caching (switch without interruption)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('routes non-active session events into its background cache instead of dropping', () => {
    const store = useChatStore()
    store.currentSessionId = 's1'
    store.handleEvent(
      makeEvent('s1', null, 'default', { type: 'thinking_block', content: { thinking: 'working' } }),
    )

    // 切到 s2（模拟 ensureSession：save → reset → 切 id）
    store.saveCurrentToBackground()
    store.reset()
    store.currentSessionId = 's2'

    // s1 后台继续推理 → 事件进缓存，不丢弃
    store.handleEvent(makeEvent('s1', null, 'default', { type: 'text_delta', delta: 'partial' }))
    store.handleEvent(makeEvent('s1', null, 'default', { type: 'done' }))

    const bg = store.backgroundSessions.get('s1')
    expect(bg).toBeDefined()
    expect(bg!.messages.some((m) => m.type === 'thinking')).toBe(true)
    expect(bg!.messages.some((m) => m.type === 'assistant' && m.content === 'partial')).toBe(true)
    expect(bg!.generating).toBe(false)
    // 当前会话（s2）不受影响
    expect(store.messages).toHaveLength(0)
  })

  it('restores the cached session (with live progress) when switching back', () => {
    const store = useChatStore()
    store.currentSessionId = 's1'
    store.handleEvent(
      makeEvent('s1', null, 'default', { type: 'thinking_block', content: { thinking: 'w' } }),
    )
    store.saveCurrentToBackground()

    // 切到 s2，s1 后台继续
    store.reset()
    store.currentSessionId = 's2'
    store.handleEvent(makeEvent('s1', null, 'default', { type: 'text_delta', delta: 'final' }))
    store.handleEvent(makeEvent('s1', null, 'default', { type: 'done' }))

    // 切回 s1：restoreFromBackground 返回 true 并恢复（含后台期间的消息）
    store.reset()
    store.currentSessionId = 's1'
    expect(store.restoreFromBackground('s1')).toBe(true)
    expect(store.messages.some((m) => m.type === 'thinking' && m.content === 'w')).toBe(true)
    expect(store.messages.some((m) => m.type === 'assistant' && m.content === 'final')).toBe(true)
    expect(store.generating).toBe(false)
  })

  it('restoreFromBackground returns false when no cache exists (first open)', () => {
    const store = useChatStore()
    expect(store.restoreFromBackground('brand-new')).toBe(false)
  })

  it('sub-agent events of a background session are routed to its cache', () => {
    const store = useChatStore()
    store.currentSessionId = 's1'
    store.saveCurrentToBackground()
    store.reset()
    store.currentSessionId = 's2'

    // s1 的子 agent（fixer）在后台跑 → 事件路由到 s1 缓存
    store.handleEvent(
      makeEvent('sub-1', 's1', 'fixer', { type: 'text_delta', delta: 'agent working' }),
    )
    store.handleEvent(makeEvent('sub-1', 's1', 'fixer', { type: 'done' }))

    const bg = store.backgroundSessions.get('s1')
    const sub = bg?.subagents.get('sub-1')
    expect(sub).toBeDefined()
    expect(sub!.messages.some((m) => m.type === 'assistant' && m.content === 'agent working')).toBe(true)
  })
})
