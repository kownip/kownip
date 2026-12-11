import '../AcquisitionDownloads.css'
import { ErrorPanel, Surface, Switch, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { useLibraryProfiles, useSetLibraryProfile, useQualityProfiles } from '../../api/queries/qualities'
import { usePatchSettings, useSettings } from '../../api/queries/settings'
import { useLibraries } from '../../api/queries/libraries'
import { byName } from '../acquisitionModel'
import { settingsKey } from '../settingsModel'

/** The server setting that makes a user's request wait for an administrator. */
const APPROVAL_KEY = 'KOWNIP_ACQUISITION_REQUIRE_APPROVAL'

/** The request settings: approval, and the quality profile each library's requests use when they name none. */
export function RequestSettingsPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const librariesQ = useLibraries()
  const profilesQ = useQualityProfiles()
  const defaultsQ = useLibraryProfiles()
  const setDefault = useSetLibraryProfile()
  const approval = settingsQ.data?.items.find((s) => settingsKey(s.key) === APPROVAL_KEY)
  const libraries = byName(librariesQ.data?.items ?? [])
  const profiles = byName(profilesQ.data?.items ?? [])
  const defaultOf = (library: string) => defaultsQ.data?.items.find((d) => d.library_id === library)?.profile_id ?? ''

  const failed = (settingsQ.isError && !settingsQ.data) || (librariesQ.isError && !librariesQ.data)
  if (failed) {
    return <ErrorPanel error={settingsQ.error ?? librariesQ.error} title="Couldn't load the request settings" onRetry={() => { void settingsQ.refetch(); void librariesQ.refetch() }} />
  }
  return (
    <div className="acq-request-settings">
      <Surface variant="panel" className="acq-settings-panel">
        <h2>Approval</h2>
        {approval ? (
          <>
            <Switch
              label="Requests need approval"
              checked={String(approval.value ?? approval.default ?? 'true') === 'true'}
              disabled={patch.isPending || approval.writable === false}
              onChange={(on) => patch.mutate({ [approval.key]: on ? 'true' : 'false' }, {
                onSuccess: () => toast(on ? 'Requests now wait for approval.' : 'Requests are now searched at once.'),
                onError: (e) => showError(e, "Couldn't change the setting"),
              })}
            />
            <p className="acq-help">When this is off, a request is searched as soon as it is made. An administrator's request never waits.</p>
          </>
        ) : (
          <p className="acq-help">{settingsQ.isPending ? 'Loading…' : 'This version of kownip has no approval setting.'}</p>
        )}
      </Surface>
      <Surface variant="panel" className="acq-settings-panel">
        <h2>Default profile</h2>
        <p className="acq-help">The quality profile a request for each library uses. With none set, kownip uses the first profile by name.</p>
        {libraries.length === 0 && !librariesQ.isPending ? (
          <EmptyState className="acq-empty">Add a library first.</EmptyState>
        ) : (
          <ul className="acq-default-list" aria-label="Default profiles">
            {libraries.map((library) => (
              <li key={library.id}>
                <label htmlFor={`default-${library.id}`}>{library.name}</label>
                <select
                  id={`default-${library.id}`}
                  value={defaultOf(library.id)}
                  disabled={setDefault.isPending}
                  onChange={(e) => setDefault.mutate(
                    { library: library.id, profile: e.target.value || null },
                    { onSuccess: () => toast(`Saved the default profile of ${library.name}.`), onError: (err) => showError(err, "Couldn't save the default profile") },
                  )}
                >
                  <option value="">The first profile by name</option>
                  {profiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                </select>
              </li>
            ))}
          </ul>
        )}
      </Surface>
    </div>
  )
}
