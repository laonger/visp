import { useChatStore } from '../stores/chat'
import { WebSocketClient } from '../api/websocket'

export function useChat() {
  const store = useChatStore()
  let wsClient: WebSocketClient | null = null

  function connectWs(): void {
    wsClient?.disconnect()
    wsClient = new WebSocketClient()
    wsClient.onMessage((event) => store.handleEvent(event))
    wsClient.connect()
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

  function respondToQuery(queryId: string, selectedIndex: number, text?: string): void {
    wsClient?.send({
      type: 'user_response',
      query_id: queryId,
      selected_index: selectedIndex,
      text: text ?? null,
    })
    store.clearPendingQuery()
  }

  function switchSession(sessionId: string): void {
    store.reset()
    wsClient?.send({ type: 'join_session', session_id: sessionId })
  }

  function disconnectWs(): void {
    wsClient?.disconnect()
    wsClient = null
  }

  return { store, connectWs, sendMessage, sendCancel, respondToQuery, switchSession, disconnectWs }
}
