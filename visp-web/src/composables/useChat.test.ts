import { createPinia, setActivePinia } from 'pinia'
import { useChat } from './useChat'
import { fetchSession, fetchSessionMessages, fetchChildSessions } from '../api/client'

vi.mock('../api/client', () => ({
  fetchSession: vi.fn(),
  fetchSessionMessages: vi.fn(),
  fetchChildSessions: vi.fn(),
}))

class MockWebSocketClient {
  isConnected = true
  disconnect = vi.fn()
  onMessage = vi.fn()
  onOpen = vi.fn()
  connect = vi.fn()
  send = vi.fn()
}

vi.mock('../api/websocket', () => ({
  WebSocketClient: MockWebSocketClient,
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
