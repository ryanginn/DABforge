import { useState } from 'react'

export function Login({ onDone }: { onDone: () => void }) {
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState<string | null>(null)
  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    const r = await fetch('./api/login', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name, password }) })
    if (r.ok) {
      setError(null)
      onDone()
    } else {
      setError(await r.text())
    }
  }
  return (
    <form className="card login" onSubmit={submit}>
      <div className="brand">
        <img src="./favicon.svg" alt="" />
        <span>
          <b>DAB</b>forge
        </span>
      </div>
      <input placeholder="Name" value={name} onChange={(e) => setName(e.target.value)} autoComplete="username" />
      <input placeholder="Password" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" />
      <button className="button" type="submit">
        Log in
      </button>
      {error && <span className="state no_data">{error}</span>}
    </form>
  )
}
