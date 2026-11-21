import { useId, useState, type FormEvent } from 'react'
import { AddIcon, Checkbox, CloneIcon, ConfirmDialog, Drawer, Select, TextInput } from '@kow/shared'
import { FormRow } from './FormRow'
import { ImportDialog } from './FormatTransfer'
import { AddCard, SettingsCard } from './SettingsCard'
import type { CustomFormat, CustomFormatTest } from '../api/client'
import { useDeleteCustomFormat, useSaveCustomFormat, useTestRelease } from '../api/formats'
import {
  MAX_CONDITIONS, MAX_CONDITION_NAME, TYPES, cloneCondition, cloneFormat, conditionTitle, conditionValue, describe, fromFormat, newCondition, newDraft, problemWith,
  refusalFor, removeCondition, ruleText, setType, toInput, typeInfo, updateCondition,
  type Draft, type DraftCondition, type Problem,
} from '../pages/formatModel'
import './ListPage.css'
import './ProfileModal.css'
import './FormatModal.css'

interface FormatModalProps {
  /** The format being edited; omit to add one. */
  format?: CustomFormat
  /** A format to start from: the new format begins as its copy. */
  clone?: CustomFormat
  onClose: () => void
  onSaved: (message: string) => void
}

/** Add or edit a custom format in a wide dialog: a name and conditions on a release at the left. At the right, a
    release name can be tried against the unsaved format. */
export function FormatModal({ format, clone, onClose, onSaved }: FormatModalProps) {
  const save = useSaveCustomFormat()
  const remove = useDeleteCustomFormat()
  const nameId = useId()
  const formId = useId()
  const [draft, setDraft] = useState<Draft>(() => (format ? fromFormat(format) : clone ? cloneFormat(clone) : newDraft()))
  const [problem, setProblem] = useState<Problem>()
  const [deleting, setDeleting] = useState(false)
  const [importing, setImporting] = useState(false)
  /** The condition step: choosing a type for a new condition, or editing one (`index` is undefined for a new one). */
  const [step, setStep] = useState<{ kind: 'pick' } | { kind: 'edit'; index?: number; condition: DraftCondition }>()

  const change = (next: Draft) => { setDraft(next); setProblem(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const found = problemWith(draft)
    if (found) return setProblem(found)
    setProblem(undefined)
    save.mutate(
      { id: format?.id, format: toInput(draft) },
      {
        onSuccess: (saved) => onSaved(`${format ? 'Saved' : 'Added'} ${saved.name}.`),
        onError: (error) => setProblem(refusalFor(error)),
      },
    )
  }

  const confirmDelete = () => {
    if (!format) return
    remove.mutate(format.id, {
      onSuccess: () => onSaved(`Deleted ${format.name}.`),
      onError: (error) => { setDeleting(false); setProblem(refusalFor(error)) },
    })
  }

  const title = format ? `Edit ${format.name}` : 'Add custom format'
  const nameProblem = problem?.field === 'name' ? problem.text : undefined
  const listProblem = problem?.field === 'conditions'
    ? problem.index === undefined ? problem.text : `Condition ${problem.index + 1}: ${problem.text}`
    : undefined
  const formProblem = problem && !problem.field ? problem.text : undefined

  const footer = (
    <>
      {!format && (
        <button className="btn drawer-foot-start" type="button" onClick={() => setImporting(true)}>Import</button>
      )}
      {format && (
        <button className="btn danger drawer-foot-start" type="button" aria-label={`Delete ${format.name}`} onClick={() => setDeleting(true)}>
          Delete
        </button>
      )}
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId} disabled={save.isPending}>
        {save.isPending ? 'Saving…' : format ? 'Save' : 'Add format'}
      </button>
    </>
  )

  return (
    <Drawer title={title} onClose={onClose} variant="modal" footer={footer}>
      <div className="acq-cols format-cols">
        <form id={formId} className="edit-form acq-form format-form" onSubmit={submit} aria-label={title}>
          <div className="acq-col">
            <FormRow label="Name" htmlFor={nameId} error={nameProblem}>
              <TextInput
                id={nameId}
                value={draft.name}
                onChange={(e) => change({ ...draft, name: e.target.value })}
                maxLength={100}
                autoComplete="off"
                aria-invalid={nameProblem ? true : undefined}
                data-autofocus={format ? undefined : ''}
              />
            </FormRow>

            <Checkbox
              label="Include custom format when renaming"
              checked={draft.includeInName ?? false}
              onChange={(e) => change({ ...draft, includeInName: e.target.checked })}
            />

            <FormRow label="Conditions" id={`${formId}-conditions`} hint={ruleText(draft)} error={listProblem}>
              <ul className="format-conditions" aria-label="Conditions">
                {draft.conditions.map((condition, index) => {
                  const label = `Condition ${index + 1}`
                  return (
                    <SettingsCard
                      key={condition.key}
                      name={conditionTitle(condition)}
                      openLabel={`Edit ${label}`}
                      onOpen={() => setStep({ kind: 'edit', index, condition })}
                      actions={[{ label: `Clone ${label}`, icon: <CloneIcon />, onPress: () => change(cloneCondition(draft, index)) }]}
                    >
                      <span className="card-chips" title={describe(condition)}>
                        <span className="card-chip"><span className="card-chip-text">{typeInfo(condition.type).label}</span></span>
                        {condition.name.trim() && conditionValue(condition) && <span className="card-chip"><span className="card-chip-text">{conditionValue(condition)}</span></span>}
                        {condition.negate && <span className="card-chip" data-kind="negate"><span className="card-chip-text">Negated</span></span>}
                        {condition.required && <span className="card-chip" data-kind="required"><span className="card-chip-text">Required</span></span>}
                      </span>
                    </SettingsCard>
                  )
                })}
                {draft.conditions.length < MAX_CONDITIONS && <AddCard label="Add condition" icon={<AddIcon />} onPress={() => setStep({ kind: 'pick' })} />}
              </ul>
            </FormRow>

            {formProblem && <p className="form-error" role="alert">{formProblem}</p>}
          </div>
        </form>

        <TryRelease draft={draft} />
      </div>

      {importing && (
        <ImportDialog
          onClose={() => setImporting(false)}
          onImport={(imported) => { setImporting(false); change(imported) }}
        />
      )}

      {step?.kind === 'pick' && (
        <TypePicker
          onClose={() => setStep(undefined)}
          onPick={(type) => setStep({ kind: 'edit', condition: newCondition(type) })}
        />
      )}

      {step?.kind === 'edit' && (
        <ConditionEditor
          key={step.condition.key}
          initial={step.condition}
          isNew={step.index === undefined}
          onClose={() => setStep(undefined)}
          onSave={(condition) => {
            const conditions = [...draft.conditions]
            if (step.index === undefined) conditions.push(condition)
            else conditions[step.index] = condition
            change({ ...draft, conditions })
            setStep(undefined)
          }}
          onDelete={step.index === undefined ? undefined : () => { change(removeCondition(draft, step.index!)); setStep(undefined) }}
        />
      )}

      {format && deleting && (
        <ConfirmDialog
          tone="danger"
          title={`Delete ${format.name}?`}
          confirmLabel="Delete"
          pendingLabel="Deleting…"
          pending={remove.isPending}
          onConfirm={confirmDelete}
          onCancel={() => setDeleting(false)}
        >
          <p>The format {format.name} is removed, with its score in every profile. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}

/** The list of condition types; picking one starts a new condition of that type. */
function TypePicker({ onPick, onClose }: { onPick: (type: DraftCondition['type']) => void; onClose: () => void }) {
  return (
    <Drawer title="Add condition" onClose={onClose}>
      <p className="drawer-note">What should the condition look at?</p>
      <ul className="format-types" aria-label="Condition types">
        {TYPES.map((t) => (
          <li key={t.type}>
            <button type="button" className="format-type" onClick={() => onPick(t.type)}>{t.label}</button>
          </li>
        ))}
      </ul>
    </Drawer>
  )
}

interface ConditionEditorProps {
  initial: DraftCondition
  isNew: boolean
  onSave: (condition: DraftCondition) => void
  onDelete?: () => void
  onClose: () => void
}

/** One condition in its own dialog: its type, its value (the entry depends on the type), and the two switches. It
    changes the format only on Save. */
function ConditionEditor({ initial, isNew, onSave, onDelete, onClose }: ConditionEditorProps) {
  const [condition, setCondition] = useState(initial)
  const [problem, setProblem] = useState<string>()
  const info = typeInfo(condition.type)
  const id = useId()
  const formId = useId()
  const holder = (c: DraftCondition): Draft => ({ name: 'x', conditions: [c] })
  const patch = (next: Partial<Omit<DraftCondition, 'key' | 'type'>>) => { setCondition(updateCondition(holder(condition), 0, next).conditions[0]!); setProblem(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    // This dialog is a child of the format form in the React tree: its submit must not reach it.
    event.stopPropagation()
    const found = problemWith(holder(condition))
    if (found) return setProblem(found.text)
    onSave(condition)
  }

  const bound = (name: 'min' | 'max', text: string) => (
    <div className="format-bound">
      <label htmlFor={`${id}-${name}`}>{text}</label>
      <TextInput
        id={`${id}-${name}`}
        inputMode="decimal"
        autoComplete="off"
        value={condition[name]}
        aria-invalid={problem ? true : undefined}
        data-autofocus={name === 'min' ? '' : undefined}
        onChange={(e) => patch({ [name]: e.target.value })}
      />
      {info.unit && <span className="format-unit">{info.unit}</span>}
    </div>
  )

  return (
    <Drawer
      title={isNew ? `Add ${info.label.toLowerCase()} condition` : `Edit ${info.label.toLowerCase()} condition`}
      onClose={onClose}
      footer={
        <>
          {onDelete && <button className="btn danger drawer-foot-start" type="button" onClick={onDelete}>Delete</button>}
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" form={formId}>{isNew ? 'Add' : 'Save'}</button>
        </>
      }
    >
      <form id={formId} className="edit-form acq-form format-condition-form" onSubmit={submit} aria-label="Condition">
        <FormRow label="Name" htmlFor={`${id}-name`} id={`${id}-name-label`} hint="Optional. Shown on the condition's card. It does not change which releases match.">
          <TextInput
            id={`${id}-name`}
            autoComplete="off"
            maxLength={MAX_CONDITION_NAME}
            placeholder={conditionValue(condition) || info.label}
            value={condition.name}
            onChange={(e) => patch({ name: e.target.value })}
          />
        </FormRow>
        <FormRow label="Type" id={`${id}-type`}>
          <Select
            field
            name="Condition type"
            value={info.label}
            items={TYPES.map((t) => ({ label: t.label, checked: t.type === condition.type, onSelect: () => { setCondition(setType(holder(condition), 0, t.type).conditions[0]!); setProblem(undefined) } }))}
          />
        </FormRow>
        {info.entry === 'range' ? (
          <FormRow label={info.field} id={`${id}-range`} error={problem}>
            <div className="format-range">{bound('min', 'From')}{bound('max', 'To')}</div>
          </FormRow>
        ) : (
          <FormRow label={info.field} htmlFor={info.entry === 'choice' ? undefined : `${id}-value`} id={`${id}-value-label`} error={problem}>
            {info.entry === 'choice' ? (
              <Select
                field
                name={info.field}
                value={info.choices?.find((c) => c.value === condition.value)?.label ?? condition.value}
                items={(info.choices ?? []).map((c) => ({ label: c.label, checked: c.value === condition.value, onSelect: () => patch({ value: c.value }) }))}
              />
            ) : (
              <TextInput
                id={`${id}-value`}
                inputMode={info.entry === 'number' ? 'numeric' : undefined}
                autoComplete="off"
                spellCheck={false}
                placeholder={info.placeholder}
                value={condition.value}
                aria-invalid={problem ? true : undefined}
                data-autofocus=""
                onChange={(e) => patch({ value: e.target.value })}
              />
            )}
          </FormRow>
        )}
        <FormRow label="Required" id={`${id}-required`} hint="If off, a release can match another condition of the same type instead.">
          <Checkbox label="A release must match this condition" checked={condition.required} onChange={(e) => patch({ required: e.target.checked })} />
        </FormRow>
        <FormRow label="Negated" id={`${id}-negated`} hint="Turns the condition around: a release that matches the value fails it.">
          <Checkbox label="Match when the release does not match" checked={condition.negate} onChange={(e) => patch({ negate: e.target.checked })} />
        </FormRow>
      </form>
    </Drawer>
  )
}

/** Parses a release name with moss and says whether the unsaved format matches it. Nothing is stored. */
function TryRelease({ draft }: { draft: Draft }) {
  const test = useTestRelease()
  const inputId = useId()
  const [name, setName] = useState('')
  const [result, setResult] = useState<CustomFormatTest>()
  const [message, setMessage] = useState<string>()

  const run = (event: FormEvent) => {
    event.preventDefault()
    if (!name.trim()) return setMessage('Type a release name.')
    const found = problemWith(draft)
    if (found) return setMessage('Fix the format first: ' + found.text)
    setMessage(undefined)
    test.mutate(
      { name: name.trim(), format: toInput(draft) },
      {
        onSuccess: setResult,
        onError: (error) => { setResult(undefined); setMessage(refusalFor(error).text) },
      },
    )
  }

  const parsed = result?.parsed
  const facts = parsed && [
    parsed.title && (parsed.year ? `${parsed.title} (${parsed.year})` : parsed.title),
    parsed.quality,
    parsed.group && `group ${parsed.group}`,
    parsed.edition,
    ...parsed.languages,
  ].filter(Boolean)

  return (
    <section className="drawer-section format-try" aria-label="Try a release">
      <h3>Try a release</h3>
      <p className="drawer-note">Type a release name to see what kownip reads from it and whether this format matches.</p>
      <form className="format-try-form" onSubmit={run}>
        <label className="sr" htmlFor={inputId}>Release name</label>
        <TextInput id={inputId} value={name} onChange={(e) => setName(e.target.value)} placeholder="The.Movie.2020.1080p.BluRay.x264-GRP" autoComplete="off" spellCheck={false} />
        <button className="btn" type="submit" disabled={test.isPending}>{test.isPending ? 'Testing…' : 'Test'}</button>
      </form>
      {message && <p className="form-error" role="alert">{message}</p>}
      {result && facts && (
        <div className="format-result" role="status">
          <p className="format-verdict" data-match={result.draft_matches ? '' : undefined}>
            {result.draft_matches ? 'This format matches.' : 'This format does not match.'}
          </p>
          <p className="drawer-note">{facts.join(' · ')}</p>
          {result.matches.length > 0 && <p className="drawer-note">Saved formats that match: {result.matches.map((m) => m.name).join(', ')}.</p>}
        </div>
      )}
    </section>
  )
}
