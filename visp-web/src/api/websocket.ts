import type { WsClientMessage, SerializableAgentEvent } from './types'
import { getWsBase } from './config'

type MessageHandler = (event: SerializableAgentEvent) => void
type OpenHandler = () => void
type CloseHandler = () => void
type ErrorHandler = (error: Event) => void
type ReconnectHandler = () => void

export class WebSocketClient {
  private ws: WebSocket | null = null
  private url: string
  private reconnectAttempts = 0
  private shouldReconnect = true
  private hasConnectedOnce = false
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private messageHandlers = new Set<MessageHandler>()
  private openHandlers = new Set<OpenHandler>()
  private closeHandlers = new Set<CloseHandler>()
  private errorHandlers = new Set<ErrorHandler>()
  private reconnectHandlers = new Set<ReconnectHandler>()

  constructor(url?: string) {
    this.url = url ?? getWsBase()
  }

  connect(): void {
    this.shouldReconnect = true
    this.reconnectAttempts = 0
    this.doConnect()
  }

  private doConnect(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    this.ws = new WebSocket(this.url)

    this.ws.onopen = () => {
      this.reconnectAttempts = 0
      // 非首次连接成功 = 断线重连成功，通知调用方恢复状态
      if (this.hasConnectedOnce) {
        this.reconnectHandlers.forEach(h => h())
      }
      this.hasConnectedOnce = true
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
      // 无限重连（指数退避，上限 30s）：服务端 EventHub 可能因慢消费
      // 静默断开慢客户端，前端必须持续重连并恢复，否则 UI 永久卡住。
      if (this.shouldReconnect) {
        this.reconnectAttempts++
        const delay = Math.min(1000 * 2 ** this.reconnectAttempts, 30000)
        this.reconnectTimer = setTimeout(() => this.doConnect(), delay)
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
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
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

  /** 断线重连成功时触发（用于重新 join 会话 + 拉取历史恢复 UI） */
  onReconnect(handler: ReconnectHandler): () => void {
    this.reconnectHandlers.add(handler)
    return () => this.reconnectHandlers.delete(handler)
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
