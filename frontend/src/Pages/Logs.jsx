import { usePoll } from '@inertiajs/react'
import { Pause, Play, ScrollText } from 'lucide-react'
import { useMemo, useState } from 'react'
import Layout from '../components/Layout'
import { LogRow } from '../components/ui'

export default function Logs({ logs, instances }) {
  const qs = new URLSearchParams(typeof window !== 'undefined' ? window.location.search : '')
  const [inst, setInst] = useState(qs.get('instance') ?? '')
  const [dir, setDir] = useState('')
  const [status, setStatus] = useState('')
  const [q, setQ] = useState('')
  const [live, setLive] = useState(true)
  const { start, stop } = usePoll(2000, { only: ['logs'] }, { autoStart: true })

  const toggle = () => { live ? stop() : start(); setLive(!live) }

  const list = useMemo(() => logs.filter((e) =>
    (!inst || e.instance === inst) && (!dir || e.direction === dir) &&
    (!status || (status === 'ok') === e.ok) &&
    (!q || JSON.stringify(e).toLowerCase().includes(q.toLowerCase()))), [logs, inst, dir, status, q])

  return (
    <Layout>
      <div className="page-head">
        <div>
          <h1>Logs de mensagens</h1>
          <p>O que foi enviado ao WhatsApp e o que ele respondeu · últimas 500 entradas em memória</p>
        </div>
        <button className="btn ghost" onClick={toggle} aria-pressed={live}>
          {live ? <Pause size={16} /> : <Play size={16} />} {live ? 'Pausar ao vivo' : 'Retomar ao vivo'}
        </button>
      </div>

      <div className="card row" style={{ alignItems: 'flex-end' }}>
        <div className="field"><label htmlFor="f-i">Instância</label>
          <select id="f-i" value={inst} onChange={(e) => setInst(e.target.value)}>
            <option value="">Todas</option>{instances.map((n) => <option key={n}>{n}</option>)}
          </select></div>
        <div className="field"><label htmlFor="f-d">Direção</label>
          <select id="f-d" value={dir} onChange={(e) => setDir(e.target.value)}>
            <option value="">Ambas</option><option value="out">Enviadas</option><option value="in">Recebidas</option>
          </select></div>
        <div className="field"><label htmlFor="f-s">Status</label>
          <select id="f-s" value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="">Todos</option><option value="ok">Sucesso</option><option value="err">Erro</option>
          </select></div>
        <div className="field" style={{ flex: 1, minWidth: 200 }}><label htmlFor="f-q">Buscar</label>
          <input id="f-q" type="search" placeholder="número, texto, id…" value={q} onChange={(e) => setQ(e.target.value)} /></div>
      </div>

      <div className="card" style={{ padding: '6px 16px' }} aria-live="polite">
        <div className="muted" style={{ fontSize: 13, padding: '8px 4px' }}>{list.length} entrada(s)</div>
        {list.length === 0
          ? <div className="empty"><ScrollText size={28} aria-hidden="true" /><div>Nada encontrado com esses filtros.</div></div>
          : list.map((e) => <LogRow key={e.id} e={e} />)}
      </div>
    </Layout>
  )
}
