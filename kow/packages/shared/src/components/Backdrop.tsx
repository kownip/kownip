import './Backdrop.css'

/** Three fixed, blurred colour fields behind everything. Decorative only. */
export function Backdrop() {
  return (
    <div className="backdrop" aria-hidden="true">
      <i />
      <i />
      <i />
    </div>
  )
}
