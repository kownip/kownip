import './pages.css'

export function Placeholder({ title }: { title: string }) {
  return (
    <>
      <div className="title-row">
        <h1>{title}</h1>
      </div>
      <p className="not-built">Not built yet.</p>
    </>
  )
}
