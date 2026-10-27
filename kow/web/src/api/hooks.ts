import { useQuery } from '@tanstack/react-query'
import { listLibraries } from './client'
import { getDashboard } from './dashboard'

export function useLibraries() {
  return useQuery({ queryKey: ['libraries'], queryFn: listLibraries })
}

export function useDashboard() {
  return useQuery({ queryKey: ['dashboard'], queryFn: getDashboard, refetchInterval: 5000 })
}
