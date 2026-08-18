import { useChatStore, registerWsSender } from '../stores/chat'
import { WebSocketClient } from '../api/websocket'

// Module-level singleton: every caller of useChat() shares the same WS
// connection, so any component can send messages without owning the client.
let wsClient: WebSocketClient | null = null
let pendingJoinSession: string | null = null

export function useChat() {
  const store = useChatStore()

  function connectWs(): void {
    wsClient?.disconnect()
    const client = new WebSocketClient()
    wsClient = client
    // 让 chat store 的 capture handler 能经同一连接回 WS 消息
    registerWsSender((msg) => wsClient?.send(msg))
    client.onMessage((event) => store.handleEvent(event))
    // The WebSocket opens asynchronously; join the session once connected
    // (and again after any auto-reconnect while still pinned to a session).
    client.onOpen(() => {
      if (pendingJoinSession) {
        client.send({ type: 'join_session', session_id: pendingJoinSession })
      }
    })
    // 断线重连成功：重新 join 会话并拉取历史，恢复 UI（服务端 EventHub
    // 可能因慢消费断开连接，期间事件会丢失，必须刷新历史兜底）。
    client.onReconnect(async () => {
      const sessionId = pendingJoinSession ?? store.currentSessionId
      if (!sessionId) return
      client.send({ type: 'join_session', session_id: sessionId })
      try {
        const { fetchSessionMessages } = await import('../api/client')
        const msgs = await fetchSessionMessages(sessionId)
        store.loadHistory(msgs)
        await store.loadChildSessions(sessionId)
      } catch (e) {
        console.error('Failed to reload history after WS reconnect:', e)
      }
    })
    client.connect()
  }

  /** Fetch the session's project_path into the store; null on failure. */
  async function loadProjectPath(sessionId: string): Promise<void> {
    try {
      const { fetchSession } = await import('../api/client')
      const session = await fetchSession(sessionId)
      store.setProjectPath(session.project_path)
    } catch {
      store.setProjectPath(null)
    }
  }

  /** Connect if needed, then (re)join the given session. */
  async function ensureSession(sessionId: string): Promise<void> {
    if (!wsClient) connectWs()
    // 切走前缓存当前会话状态（含实时消息），切回时恢复——后台推理不中断，
    // 切走期间的事件会继续路由到缓存。
    store.saveCurrentToBackground()
    store.reset()
    store.currentSessionId = sessionId
    pendingJoinSession = sessionId
    if (wsClient?.isConnected) {
      wsClient.send({ type: 'join_session', session_id: sessionId })
    }
    // 有后台缓存 → 直接恢复（含切走期间的实时进度）
    if (store.restoreFromBackground(sessionId)) {
      await loadProjectPath(sessionId)
      return
    }
    // 首次打开：Fetch and load history
    try {
      const { fetchSessionMessages } = await import('../api/client')
      const msgs = await fetchSessionMessages(sessionId)
      store.loadHistory(msgs)
      // Fetch child sessions (sub-agent messages) to populate agent block drawers
      await store.loadChildSessions(sessionId)
    } catch (e) {
      console.error('Failed to load session history:', e)
    }
    await loadProjectPath(sessionId)
  }

  async function switchSession(sessionId: string): Promise<void> {
    store.reset()
    store.currentSessionId = sessionId
    pendingJoinSession = sessionId
    if (wsClient?.isConnected) {
      wsClient.send({ type: 'join_session', session_id: sessionId })
    }
    await loadProjectPath(sessionId)
  }

  function sendMessage(text: string, sessionId: string): void {
    store.appendUserMessage(text)
    store.setGenerating(true)
    wsClient?.send({
      type: 'user_input',
      text,
      session_id: sessionId,
      request_id: crypto.randomUUID(),
    })
  }

  function sendCancel(sessionId: string): void {
    wsClient?.send({ type: 'cancel', session_id: sessionId })
  }

  function sendConfigUpdate(sessionId: string, config: { model_key?: string; temperature?: number }): void {
    const wsConfig: Record<string, unknown> = {}
    if (config.model_key !== undefined) wsConfig.model_key = config.model_key
    if (config.temperature !== undefined) wsConfig.temperature = config.temperature
    wsClient?.send({
      type: 'config_update',
      session_id: sessionId,
      config: wsConfig,
    })
  }

  function respondToQuery(queryId: string, selectedIndex: number, text?: string): void {
    wsClient?.send({
      type: 'user_response',
      query_id: queryId,
      selected_index: selectedIndex,
      text: text ?? null,
    })
    // 内联问答：保留消息并标记已选状态（替代原全屏弹窗的 clearPendingQuery）
    store.answerQuery(queryId, selectedIndex, text)
  }

  function disconnectWs(): void {
    wsClient?.disconnect()
    wsClient = null
    registerWsSender(null)
    pendingJoinSession = null
  }

  return {
    store,
    connectWs,
    ensureSession,
    sendMessage,
    sendCancel,
    sendConfigUpdate,
    respondToQuery,
    switchSession,
    disconnectWs,
  }
}
