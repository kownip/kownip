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
