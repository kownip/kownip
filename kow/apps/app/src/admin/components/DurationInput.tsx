import { useState } from 'react'
import { Select, TextInput, isCommitEnter } from '@kow/shared'
import { durationSeconds, joinDuration, splitDuration, UNIT_ORDER, type DurationUnit } from '../pages/durationModel'
import './DurationInput.css'

const UNIT_LABEL: Record<DurationUnit, string> = { seconds: 'seconds', minutes: 'minutes', hours: 'hours', days: 'days' }

/** A length of time as a number and a unit. `value` is a moss duration (`6h0m0s`); `onCommit` gets one back (`6h`).
    A value that is not a whole number in the chosen unit is refused with `onInvalid`. */
export function DurationInput({ value, label, labelledBy, describedBy, invalid, disabled, onCommit, onInvalid }: {
  value: string
  label: string
  labelledBy?: string
  describedBy?: string
  invalid?: boolean
  disabled?: boolean
  onCommit: (text: string) => void
  onInvalid?: (message: string) => void
}) {
  const seconds = durationSeconds(value)
  const start = seconds === undefined ? { amount: 0, unit: 'hours' as DurationUnit } : splitDuration(seconds)
  const [amount, setAmount] = useState(String(start.amount))
  const [unit, setUnit] = useState<DurationUnit>(start.unit)
  const [typing, setTyping] = useState(false)

  // A fresh value from moss replaces what is shown, unless the person is typing (set during render, not in an effect).
  const [seen, setSeen] = useState(value)
  if (seen !== value) {
    setSeen(value)
    const s = durationSeconds(value)
    if (!typing && s !== undefined) {
      const next = splitDuration(s)
      setAmount(String(next.amount))
      setUnit(next.unit)
    }
  }

  const send = (nextAmount: string, nextUnit: DurationUnit) => {
    setTyping(false)
    if (!/^\d+$/.test(nextAmount.trim())) { onInvalid?.('Enter a whole number.'); return }
    const text = joinDuration(Number(nextAmount), nextUnit)
    if (durationSeconds(text) === durationSeconds(value)) return
    onCommit(text)
  }

  return (
    <span className="duration-input">
      <TextInput
        aria-label={labelledBy ? undefined : label}
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        aria-invalid={invalid ? true : undefined}
        inputMode="numeric"
        autoComplete="off"
        value={amount}
        disabled={disabled}
        onChange={(e) => { setTyping(true); setAmount(e.target.value) }}
        onBlur={() => send(amount, unit)}
        onKeyDown={(e) => { if (isCommitEnter(e)) e.currentTarget.blur() }}
      />
      <Select
        name={`${label} unit`}
        value={UNIT_LABEL[unit]}
        field
        disabled={disabled}
        items={UNIT_ORDER.toReversed().map((u) => ({
          label: UNIT_LABEL[u],
          checked: u === unit,
          onSelect: () => { setUnit(u); send(amount, u) },
        }))}
      />
    </span>
  )
}
