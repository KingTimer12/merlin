import { Link, useForm } from '@inertiajs/react'
import { AlertTriangle, BookOpen, Eye, EyeOff, LogIn, MessagesSquare } from 'lucide-react'
import { useState } from 'react'

export default function Login({ error }) {
  const form = useForm({ apikey: '' })
  const [show, setShow] = useState(false)
  return (
    <main className="login">
      <form className="card fade-in" onSubmit={(e) => { e.preventDefault(); form.post('/login') }}>
        <div className="sigil" aria-hidden="true"><MessagesSquare size={26} /></div>
        <h1 style={{ textAlign: 'center' }}>Merlin</h1>
        <p className="muted" style={{ textAlign: 'center', margin: '6px 0 24px' }}>Informe a API key para acessar o painel.</p>
        <div className="field">
          <label htmlFor="apikey">API key</label>
          <div style={{ position: 'relative' }}>
            <input id="apikey" type={show ? 'text' : 'password'} autoComplete="current-password" autoFocus required
              value={form.data.apikey} onChange={(e) => form.setData('apikey', e.target.value)}
              aria-invalid={!!error} aria-describedby={error ? 'login-err' : 'login-help'} style={{ width: '100%', paddingRight: 48 }} />
            <button type="button" className="btn ghost icon-btn" onClick={() => setShow(!show)}
              aria-label={show ? 'Ocultar chave' : 'Mostrar chave'}
              style={{ position: 'absolute', right: 0, top: 0, border: 0 }}>
              {show ? <EyeOff size={18} /> : <Eye size={18} />}
            </button>
          </div>
          {error
            ? <div id="login-err" className="alert" role="alert"><AlertTriangle size={16} />{error}. Confira MERLIN_API_KEY.</div>
            : <div id="login-help" className="help">O valor de MERLIN_API_KEY do servidor.</div>}
        </div>
        <button className="btn" style={{ width: '100%', marginTop: 20 }} disabled={form.processing || !form.data.apikey}>
          <LogIn size={16} /> {form.processing ? 'Entrando…' : 'Entrar'}
        </button>
        <div style={{ textAlign: 'center', marginTop: 16 }}>
          <Link href="/docs" className="row" style={{ justifyContent: 'center', gap: 6 }}><BookOpen size={14} /> Ler a documentação</Link>
        </div>
      </form>
    </main>
  )
}
