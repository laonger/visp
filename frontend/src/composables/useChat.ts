import { useChatStore } from '../stores/chat'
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
    client.onMessage((event) => store.handleEvent(event))
    // The WebSocket opens asynchronously; join the session once connected
    // (and again after any auto-reconnect while still pinned to a session).
    client.onOpen(() => {
      if (pendingJoinSession) {
        client.send({ type: 'join_session', session_id: pendingJoinSession })
      }
    })
    client.connect()
  }

  /** Connect if needed, then (re)join the given session. */
  function ensureSession(sessionId: string): void {
    if (!wsClient) connectWs()
    store.reset()
    pendingJoinSession = sessionId
    if (wsClient?.isConnected) {
      wsClient.send({ type: 'join_session', session_id: sessionId })
    }
  }

  function switchSession(sessionId: string): void {
    store.reset()
    pendingJoinSession = sessionId
    if (wsClient?.isConnected) {
      wsClient.send({ type: 'join_session', session_id: sessionId })
    }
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

  function sendCancel(): void {
    wsClient?.send({ type: 'cancel' })
  }

  function sendConfigUpdate(sessionId: string, modelKey: string): void {
    wsClient?.send({
      type: 'config_update',
      session_id: sessionId,
      config: { model_key: modelKey },
    })
  }

  function respondToQuery(queryId: string, selectedIndex: number, text?: string): void {
    wsClient?.send({
      type: 'user_response',
      query_id: queryId,
      selected_index: selectedIndex,
      text: text ?? null,
    })
    store.clearPendingQuery()
  }

  function disconnectWs(): void {
    wsClient?.disconnect()
    wsClient = null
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
