import { computed } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { fetchHealth } from '../api/client'

export function useDaemonHealth() {
  const query = useQuery({
    queryKey: ['health'],
    queryFn: fetchHealth,
    refetchInterval: 5000,
  })

  const isAlive = computed(() => query.data.value?.alive ?? false)
  const version = computed(() => query.data.value?.version ?? '')

  return { isAlive, version }
}
