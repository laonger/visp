import { createPinia, setActivePinia } from 'pinia'
import { useChatStore } from './chat'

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
