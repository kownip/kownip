import { useQuery } from '@tanstack/react-query'
import { listLibraries } from './client'

export function useLibraries() {
  return useQuery({ queryKey: ['libraries'], queryFn: listLibraries })
}
