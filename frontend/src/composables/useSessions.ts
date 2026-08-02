import { useQuery, useMutation, useQueryClient } from '@tanstack/vue-query'
import { fetchSessions, createSession, deleteSession } from '../api/client'

export function useSessions() {
  const queryClient = useQueryClient()

  const query = useQuery({
    queryKey: ['sessions'],
    queryFn: fetchSessions,
  })

  const createSessionMutation = useMutation({
    mutationFn: createSession,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['sessions'] })
    },
  })

  const deleteSessionMutation = useMutation({
    mutationFn: deleteSession,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['sessions'] })
    },
  })

  return {
    sessions: query.data,
    isLoading: query.isLoading,
    error: query.error,
    createSession: createSessionMutation,
    deleteSession: deleteSessionMutation,
  }
}
