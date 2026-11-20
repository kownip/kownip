import { useId, useState, type FormEvent } from 'react'
import { Checkbox, ChevronIcon, ConfirmDialog, Drawer, Switch, TextInput } from '@kow/shared'
import type { QualityProfile } from '../api/client'
import { useDeleteQualityProfile, useSaveQualityProfile } from '../api/quality'
import {
  fromProfile, groupWithNext, moveItem, newDraft, problemWith, refusalFor, renameGroup, setAllowed, setCutoff, summary,
  toInput, ungroup,
  type Draft, type Problem,
} from '../pages/acquisitionModel'
import './ListPage.css'
import './ProfileDrawer.css'

interface ProfileDrawerProps {
  /** The profile being edited; omit to add one. */
  profile?: QualityProfile
  /** Every quality key with its display name, worst first (as moss lists them). */
  qualities: { key: string; name: string }[]
  onClose: () => void
  onSaved: (message: string) => void
}

/** Add or edit a quality profile. The list runs best first. A row is allowed or not; the cutoff is the allowed
    row where upgrades stop; a group makes its qualities rank the same. */
export function ProfileDrawer({ profile, qualities, onClose, onSaved }: ProfileDrawerProps) {
  const save = useSaveQualityProfile()
  const remove = useDeleteQualityProfile()
  const nameId = useId()
  const cutoffGroup = useId()
  const [draft, setDraft] = useState<Draft>(() => (profile ? fromProfile(profile) : newDraft(qualities)))
  const [problem, setProblem] = useState<Problem>()
  const [deleting, setDeleting] = useState(false)
  const names = new Map(qualities.map((q) => [q.key, q.name]))
  const nameOf = (key: string) => names.get(key) ?? key
  const labelOf = (item: Draft['items'][number]) => item.name ?? nameOf(item.qualities[0] ?? '')

  const change = (next: Draft) => { setDraft(next); setProblem(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const found = problemWith(draft)
    if (found) return setProblem(found)
    setProblem(undefined)
    save.mutate(
      { id: profile?.id, profile: toInput(draft) },
      {
        onSuccess: (saved) => onSaved(`${profile ? 'Saved' : 'Added'} ${saved.name}.`),
        onError: (error) => setProblem(refusalFor(error)),
      },
    )
  }

  const confirmDelete = () => {
    if (!profile) return
    remove.mutate(profile.id, {
      onSuccess: () => onSaved(`Deleted ${profile.name}.`),
      onError: (error) => { setDeleting(false); setProblem(refusalFor(error)) },
    })
  }

  const title = profile ? `Edit ${profile.name}` : 'Add quality profile'
  const nameProblem = problem?.field === 'name' ? problem.text : undefined
  const itemsProblem = problem?.field === 'items' ? problem.text : undefined
  const formProblem = problem && !problem.field ? problem.text : undefined
  const last = draft.items.length - 1

  return (
    <Drawer title={title} onClose={onClose}>
      <form className="edit-form profile-form" onSubmit={submit} aria-label={title}>
        <div className="field">
          <label htmlFor={nameId}>Name</label>
          <TextInput
            id={nameId}
            value={draft.name}
            onChange={(e) => change({ ...draft, name: e.target.value })}
            maxLength={100}
            autoComplete="off"
            aria-invalid={nameProblem ? true : undefined}
            aria-describedby={nameProblem ? `${nameId}-error` : undefined}
            data-autofocus={profile ? undefined : ''}
          />
          {nameProblem && <p className="form-error" id={`${nameId}-error`} role="alert">{nameProblem}</p>}
        </div>

        <div className="field">
          <Switch label="Allow upgrades" checked={draft.upgradeAllowed} onChange={(on) => change({ ...draft, upgradeAllowed: on })} />
          <span className="field-hint">Off: a file is replaced only while it is below the cutoff.</span>
        </div>

        <fieldset className="profile-items">
          <legend>Qualities, best first</legend>
          <p className="field-hint">Tick the qualities to accept. Pick the cutoff: moss stops looking for a better quality once a file reaches it.</p>
          <ol>
            {draft.items.map((item, index) => {
              const label = labelOf(item)
              const isGroup = item.qualities.length > 1 || item.name !== undefined
              return (
                <li key={item.qualities.join(',')} className="profile-item" data-allowed={item.allowed || undefined} data-cutoff={draft.cutoff === index || undefined}>
                  <Checkbox
                    aria-label={`Allow ${label}`}
                    checked={item.allowed}
                    onChange={(e) => change(setAllowed(draft, index, e.target.checked))}
                  />
                  <div className="profile-item-text">
                    {isGroup ? (
                      <TextInput
                        className="profile-group-name"
                        aria-label={`Group name for ${item.qualities.map(nameOf).join(', ')}`}
                        value={item.name ?? ''}
                        onChange={(e) => change(renameGroup(draft, index, e.target.value))}
                      />
                    ) : (
                      <span className="profile-item-name">{label}</span>
                    )}
                    {isGroup && <span className="profile-item-sub">{item.qualities.map(nameOf).join(', ')}</span>}
                  </div>
                  <label className="profile-cutoff">
                    <input
                      type="radio"
                      name={cutoffGroup}
                      aria-label={`Cutoff: ${label}`}
                      checked={draft.cutoff === index}
                      disabled={!item.allowed}
                      onChange={() => change(setCutoff(draft, index))}
                    />
                    <span>Cutoff</span>
                  </label>
                  <div className="profile-item-actions">
                    <button type="button" className="icon-btn" aria-label={`Move ${label} up`} disabled={index === 0} onClick={() => change(moveItem(draft, index, -1))}>
                      <ChevronIcon />
                    </button>
                    <button type="button" className="icon-btn profile-down" aria-label={`Move ${label} down`} disabled={index === last} onClick={() => change(moveItem(draft, index, 1))}>
                      <ChevronIcon />
                    </button>
                    {isGroup && item.qualities.length > 1 ? (
                      <button type="button" className="btn text" onClick={() => change(ungroup(draft, index))}>Ungroup {label}</button>
                    ) : (
                      index < last && (
                        <button type="button" className="btn text" onClick={() => change(groupWithNext(draft, index, nameOf))}>Group {label} with next</button>
                      )
                    )}
                  </div>
                </li>
              )
            })}
          </ol>
          {itemsProblem && <p className="form-error" role="alert">{itemsProblem}</p>}
        </fieldset>

        <p className="profile-summary" role="status">{summary(draft, nameOf)}</p>

        {formProblem && <p className="form-error" role="alert">{formProblem}</p>}
        <div className="edit-actions">
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={save.isPending}>
            {save.isPending ? 'Saving…' : profile ? 'Save' : 'Add profile'}
          </button>
        </div>
      </form>

      {profile && (
        <section className="drawer-section" aria-label="Delete">
          <h3>Delete</h3>
          <p className="drawer-note">Removes the profile. Nothing uses profiles yet, so no library or request changes.</p>
          <button className="btn" type="button" onClick={() => setDeleting(true)}>Delete {profile.name}</button>
        </section>
      )}

      {profile && deleting && (
        <ConfirmDialog
          tone="danger"
          title={`Delete ${profile.name}?`}
          confirmLabel="Delete"
          pendingLabel="Deleting…"
          pending={remove.isPending}
          onConfirm={confirmDelete}
          onCancel={() => setDeleting(false)}
        >
          <p>The profile {profile.name} is removed. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}
