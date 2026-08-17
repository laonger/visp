import { createPinia, setActivePinia } from 'pinia'
import { useChat } from './useChat'
import { fetchSession, fetchSessionMessages, fetchChildSessions } from '../api/client'

vi.mock('../api/client', () => ({
  fetchSession: vi.fn(),
  fetchSessionMessages: vi.fn(),
  fetchChildSessions: vi.fn(),
}))

const { mockWs } = vi.hoisted(() => {
  const send = vi.fn()
  return {
    mockWs: {
      isConnected: true,
      disconnect: vi.fn(),
      onMessage: vi.fn(),
      onOpen: vi.fn(),
      onReconnect: vi.fn(),
      connect: vi.fn(),
      send,
    },
  }
})

vi.mock('../api/websocket', () => ({
  WebSocketClient: class {
    isConnected = mockWs.isConnected
    disconnect = mockWs.disconnect
    onMessage = mockWs.onMessage
    onOpen = mockWs.onOpen
    onReconnect = mockWs.onReconnect
    connect = mockWs.connect
    send = mockWs.send
  },
}))

function makeSession(projectPath: string) {
  return {
    session_id: 's1',
    status: 'idle',
    project_path: projectPath,
    model_key: '',
    model: '',
    last_user_message: '',
    available_models: [],
    model_keys: [],
  }
}

describe('useChat projectPath caching', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    // Reset module-level wsClient singleton between tests
    useChat().disconnectWs()
    vi.clearAllMocks()
    vi.mocked(fetchSessionMessages).mockResolvedValue([])
    vi.mocked(fetchChildSessions).mockResolvedValue([])
  })

  it('ensureSession sets projectPath from fetchSession', async () => {
    vi.mocked(fetchSession).mockResolvedValue(makeSession('/proj/alpha'))
    const { ensureSession, store } = useChat()
    await ensureSession('s1')
    expect(fetchSession).toHaveBeenCalledWith('s1')
    expect(store.projectPath).toBe('/proj/alpha')
  })

  it('switchSession updates projectPath from fetchSession', async () => {
    vi.mocked(fetchSession).mockResolvedValue(makeSession('/proj/beta'))
    const { switchSession, store } = useChat()
    await switchSession('s1')
    expect(fetchSession).toHaveBeenCalledWith('s1')
    expect(store.projectPath).toBe('/proj/beta')
  })

  it('ensureSession sets projectPath to null when fetchSession fails', async () => {
    vi.mocked(fetchSession).mockRejectedValue(new Error('boom'))
    const { ensureSession, store } = useChat()
    await ensureSession('s1')
    expect(store.projectPath).toBeNull()
  })

  it('switchSession sets projectPath to null when fetchSession fails', async () => {
    vi.mocked(fetchSession).mockRejectedValue(new Error('boom'))
    const { switchSession, store } = useChat()
    await switchSession('s1')
    expect(store.projectPath).toBeNull()
  })

  it('does not leave stale projectPath after switching to a session without one', async () => {
    vi.mocked(fetchSession).mockResolvedValue(makeSession('/proj/first'))
    const { ensureSession, switchSession, store } = useChat()
    await ensureSession('s1')
    expect(store.projectPath).toBe('/proj/first')

    vi.mocked(fetchSession).mockRejectedValue(new Error('boom'))
    await switchSession('s2')
    expect(store.projectPath).toBeNull()
  })
})

describe('useChat respondToQuery (user query inline)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    // Reset module-level wsClient singleton between tests
    useChat().disconnectWs()
    vi.clearAllMocks()
    vi.mocked(fetchSessionMessages).mockResolvedValue([])
    vi.mocked(fetchChildSessions).mockResolvedValue([])
  })

  it('respondToQuery 发送 user_response WS 消息（query_id/selected_index/text）', () => {
    const { connectWs, respondToQuery } = useChat()
    connectWs()

    respondToQuery('q1', 2, 'custom answer')

    expect(mockWs.send).toHaveBeenCalledWith({
      type: 'user_response',
      query_id: 'q1',
      selected_index: 2,
      text: 'custom answer',
    })
  })

  it('respondToQuery 调用 store.answerQuery 标记消息已答', () => {
    const { connectWs, respondToQuery, store } = useChat()
    connectWs()
    store.currentSessionId = 's1'
    store.handleEvent({
      session_id: 's1',
      agent_name: 'main',
      parent_session_id: null,
      parent_session_name: null,
      event: {
        type: 'user_query',
        query_id: 'q1',
        message: 'Continue?',
        options: ['Yes', 'No'],
        allow_other: true,
      },
    })

    respondToQuery('q1', 1)

    const msg = store.messages.find((m) => m.type === 'user_query')!
    expect(msg.answered).toBe(true)
    expect(msg.selectedIndex).toBe(1)
    expect(store.pendingQuery).toBeNull()
  })
})
