import '../AcquisitionDownloads.css'
import { ErrorPanel, Surface, Switch, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { useAcquisitionDefaults, useLibraryProfiles, useSetAcquisitionDefaults, useSetLibraryProfile, useQualityProfiles } from '../../api/queries/qualities'
import { usePatchSettings, useSettings } from '../../api/queries/settings'
import { useLibraries } from '../../api/queries/libraries'
import { byName } from '../acquisitionModel'
import { settingsKey } from '../settingsModel'

/** The server setting that makes a user's request wait for an administrator. */
const APPROVAL_KEY = 'KOWNIP_ACQUISITION_REQUIRE_APPROVAL'

/** The request settings: approval, the stored defaults (the server's profile, the library of each kind), and the
    quality profile each library's requests use when they name none. Every default is a stored id: a rename moves none. */
export function RequestSettingsPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const settingsQ = useSettings()
  const patch = usePatchSettings()
  const librariesQ = useLibraries()
  const profilesQ = useQualityProfiles()
  const defaultsQ = useLibraryProfiles()
  const setDefault = useSetLibraryProfile()
  const serverQ = useAcquisitionDefaults()
  const setServer = useSetAcquisitionDefaults()
  const approval = settingsQ.data?.items.find((s) => settingsKey(s.key) === APPROVAL_KEY)
  const libraries = byName(librariesQ.data?.items ?? [])
  const profiles = byName(profilesQ.data?.items ?? [])
  const defaultOf = (library: string) => defaultsQ.data?.items.find((d) => d.library_id === library)?.profile_id ?? ''
  const server = serverQ.data
  const serverProfile = profiles.find((p) => p.id === server?.profile_id)
  const saveServer = (body: Parameters<typeof setServer.mutate>[0], done: string) =>
    setServer.mutate(body, { onSuccess: () => toast(done), onError: (err) => showError(err, "Couldn't save the default") })
  const libraryDefault = (kind: 'movies' | 'shows', label: string) => {
    const field = kind === 'movies' ? 'movies_library_id' : 'shows_library_id'
    const id = `default-library-${kind}`
    return (
      <li>
        <label htmlFor={id}>{label}</label>
        <select
          id={id}
          aria-label={`Default library for ${label.toLowerCase()}`}
          value={server?.[field] ?? ''}
          disabled={setServer.isPending || !server}
          onChange={(e) => saveServer({ [field]: e.target.value || null }, `Saved the default library for ${label.toLowerCase()}.`)}
        >
          <option value="">None: a request names its library</option>
          {libraries.filter((l) => l.kind === kind).map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
        </select>
      </li>
    )
  }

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
        <h2>Defaults</h2>
        <p className="acq-help">What a request uses when it names nothing. With no default library, a request uses the only library of its kind that the user can see, or must name one.</p>
        <ul className="acq-default-list" aria-label="Defaults">
          <li>
            <label htmlFor="default-server-profile">Profile</label>
            <select
              id="default-server-profile"
              aria-label="Default profile"
              value={server?.profile_id ?? ''}
              disabled={setServer.isPending || !server || profiles.length === 0}
              onChange={(e) => saveServer({ profile_id: e.target.value }, 'Saved the default profile.')}
            >
              {!server?.profile_id && <option value="">No profile yet</option>}
              {profiles.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select>
          </li>
          {libraryDefault('movies', 'Films')}
          {libraryDefault('shows', 'Shows')}
        </ul>
      </Surface>
      <Surface variant="panel" className="acq-settings-panel">
        <h2>Default profile of each library</h2>
        <p className="acq-help">The quality profile a request for each library uses. With none set, the library uses the default profile above.</p>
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
                  <option value="">{serverProfile ? `The default (${serverProfile.name})` : 'The default profile'}</option>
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
