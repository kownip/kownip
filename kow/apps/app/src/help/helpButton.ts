import { useEffect, useSyncExternalStore } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useAuth } from '@kow/shared'
import { loadAppearanceDoc, saveAppearance, type AppearanceDoc } from '../preferences/appearanceDoc'

const KEY = ['preferences', 'appearance']

/** Whether to show the floating `?` button: a setting saved on moss in the viewer's appearance document, so it
    follows them to any device. It is on until they turn it off; nothing shows until moss has answered, so a person
    who turned it off never sees it flash in. */
export function useHelpButton() {
  const client = useQueryClient()
  const { state } = useAuth()
  const doc = useQuery({ queryKey: KEY, queryFn: loadAppearanceDoc, enabled: state.status === 'signedIn' })
  const save = useMutation({
    mutationFn: (on: boolean) => saveAppearance({ keyboardHelpButton: on }),
    // The switch moves at once; a refusal puts it back.
    onMutate: async (on) => {
      await client.cancelQueries({ queryKey: KEY })
      const before = client.getQueryData<AppearanceDoc>(KEY)
      client.setQueryData<AppearanceDoc>(KEY, { ...(before ?? { version: 1 }), keyboardHelpButton: on })
      return { before }
    },
    onError: (_err, _on, ctx) => { if (ctx?.before) client.setQueryData(KEY, ctx.before) },
    onSettled: () => client.invalidateQueries({ queryKey: KEY }),
  })
  const saveTips = useMutation({
    mutationFn: (shown: boolean) => saveAppearance({ keyboardTipsDisabled: !shown }),
    onSuccess: (saved) => { client.setQueryData(KEY, saved) },
    onSettled: () => client.invalidateQueries({ queryKey: KEY }),
  })
  return {
    tipsReady: doc.isSuccess,
    tipsDisabled: doc.data?.keyboardTipsDisabled === true,
    setTipsShown: saveTips.mutate,
    savingTips: saveTips.isPending,
    tipsFailed: saveTips.isError,
    tipsLoadFailed: doc.isError,
    retryTips: doc.refetch,
    ready: doc.isSuccess || doc.isError,
    shown: doc.data?.keyboardHelpButton !== false,
    failed: save.isError,
    set: save.mutate,
  }
}

/* A page that fills the window to its bottom right corner (the Watch Together page) hides the floating button while it is on screen,
   as the player does by its route. The `?` key still opens the help. */
let hiders = 0
const listeners = new Set<() => void>()
const notify = () => listeners.forEach((fn) => fn())
const watch = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn) } }

/** Hides the floating `?` button while the calling component is mounted. */
export function useHideHelpButton() {
  useEffect(() => {
    hiders += 1
    notify()
    return () => { hiders -= 1; notify() }
  }, [])
}

/** Whether a page on screen hides the floating `?` button. */
export const useHelpButtonHidden = (): boolean => useSyncExternalStore(watch, () => hiders > 0, () => false)
