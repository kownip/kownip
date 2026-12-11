import './pages.css'

export function Placeholder({ title }: { title: string }) {
  return (
    <>
      <div className="kow-page-title">
        <h1>{title}</h1>
      </div>
      <p className="not-built">Not built yet.</p>
    </>
  )
}
