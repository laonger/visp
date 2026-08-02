import type { WsClientMessage, SerializableAgentEvent } from './types'

type MessageHandler = (event: SerializableAgentEvent) => void
type OpenHandler = () => void
type CloseHandler = () => void
type ErrorHandler = (error: Event) => void

export class WebSocketClient {
  private ws: WebSocket | null = null
  private url: string
  private reconnectAttempts = 0
  private maxReconnectAttempts = 3
  private shouldReconnect = true
  private messageHandlers = new Set<MessageHandler>()
  private openHandlers = new Set<OpenHandler>()
  private closeHandlers = new Set<CloseHandler>()
  private errorHandlers = new Set<ErrorHandler>()

  constructor(url?: string) {
    // Default: same host as page, ws:// or wss:// based on protocol
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
    this.url = url ?? `${proto}//${window.location.host}/api/chat`
  }

  connect(): void {
    this.shouldReconnect = true
    this.doConnect()
  }

  private doConnect(): void {
    this.ws = new WebSocket(this.url)

    this.ws.onopen = () => {
      this.reconnectAttempts = 0
      this.openHandlers.forEach(h => h())
    }

    this.ws.onmessage = (e: MessageEvent) => {
      try {
        const data: SerializableAgentEvent = JSON.parse(e.data)
        this.messageHandlers.forEach(h => h(data))
      } catch {
        console.error('Failed to parse WS message:', e.data)
      }
    }

    this.ws.onclose = () => {
      this.closeHandlers.forEach(h => h())
      if (this.shouldReconnect && this.reconnectAttempts < this.maxReconnectAttempts) {
        this.reconnectAttempts++
        const delay = Math.min(1000 * 2 ** this.reconnectAttempts, 8000)
        setTimeout(() => this.doConnect(), delay)
      }
    }

    this.ws.onerror = (error) => {
      this.errorHandlers.forEach(h => h(error))
    }
  }

  send(msg: WsClientMessage): void {
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(msg))
    }
  }

  disconnect(): void {
    this.shouldReconnect = false
    this.ws?.close()
    this.ws = null
  }

  onMessage(handler: MessageHandler): () => void {
    this.messageHandlers.add(handler)
    return () => this.messageHandlers.delete(handler)
  }

  onOpen(handler: OpenHandler): () => void {
    this.openHandlers.add(handler)
    return () => this.openHandlers.delete(handler)
  }

  onClose(handler: CloseHandler): () => void {
    this.closeHandlers.add(handler)
    return () => this.closeHandlers.delete(handler)
  }

  onError(handler: ErrorHandler): () => void {
    this.errorHandlers.add(handler)
    return () => this.errorHandlers.delete(handler)
  }

  get isConnected(): boolean {
    return this.ws?.readyState === WebSocket.OPEN
  }
}
