import { computed } from 'vue'
import { useSessions } from './useSessions'

export function useModels() {
  const { sessions } = useSessions()

  // Phase 1: derive from the first session. Will be improved when the
  // daemon exposes per-session `available_models`.
  const models = computed(() => sessions.value?.[0]?.available_models ?? [])

  return { models }
}
