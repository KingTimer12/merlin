import { router, usePoll } from '@inertiajs/react'
import { AlertTriangle, ChevronDown, Plus, RefreshCw, Send, ShieldCheck, ShieldOff, Trash2, X } from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { useCallback, useEffect, useMemo, useState } from 'react'
import Layout from '../components/Layout'
import { api, fmtNum } from '../components/ui'

const STATUS = {
  running: 'enviando', waiting: 'aguardando', completed: 'concluído', cancelled: 'cancelado', halted: 'interrompido',
}
const RSTATUS = { pending: 'pendente', sent: 'enviada', failed: 'falhou', skipped: 'ignorada' }
const ACTIVE = new Set(['running', 'waiting'])

/** "5511999999999" or "5511999999999, nome=Ana, cidade=Recife" per line. */
function parseRecipients(text) {
  const out = []
  let invalid = 0
  for (const raw of text.split('\n')) {
    const line = raw.trim()
    if (!line) continue
    const [number, ...rest] = line.split(/[,;]/).map((s) => s.trim())
    const digits = number.replace(/\D/g, '')
    if (digits.length < 8 || digits.length > 15) { invalid++; continue }
    const vars = {}
    for (const p of rest) {
      const i = p.indexOf('=')
      if (i > 0) vars[p.slice(0, i).trim()] = p.slice(i + 1).trim()
    }
    out.push(Object.keys(vars).length ? { number, vars } : number)
  }
  return { list: out, invalid }
}

function policySummary(p) {
  return [
    `pausa aleatória de ${p.minDelayMs / 1000} a ${p.maxDelayMs / 1000}s entre mensagens`,
    p.breakEvery > 0 && `pausa longa (${Math.round(p.breakMinSecs / 60)} a ${Math.round(p.breakMaxSecs / 60)} min) a cada ${p.breakEvery} envios`,
    `limite de ${p.hourlyCap} por hora e ${p.dailyCap} por dia por instância`,
    p.warmup && 'aquecimento gradual para números novos',
    `para após ${p.maxConsecutiveFailures} falhas seguidas`,
    `até ${p.maxBatch} destinatários por lote`,
  ].filter(Boolean)
}

function NewBatch({ instances, policy }) {
  const connected = instances.filter((i) => i.status === 'open')
  const [instance, setInstance] = useState('')
  const [text, setText] = useState('')
  const [rcpts, setRcpts] = useState('')
  const [consent, setConsent] = useState(false)
  const [safeguards, setSafeguards] = useState(true)
  const [risk, setRisk] = useState(false)
  const [delayMs, setDelayMs] = useState(0)
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState(null)
  const [result, setResult] = useState(null)

  const parsed = useMemo(() => parseRecipients(rcpts), [rcpts])
  const target = instance || connected[0]?.name || ''
  const ready = target && text.trim() && parsed.list.length > 0 && consent && (safeguards || risk)

  const submit = async (e) => {
    e.preventDefault()
    setErr(null); setResult(null); setBusy(true)
    try {
      const body = { consent, text, recipients: parsed.list, safeguards }
      if (!safeguards) { body.acknowledgeRisk = risk; body.delayMs = Number(delayMs) || 0 }
      const res = await api('POST', `/message/sendBatch/${target}`, body)
      setResult(res)
      setRcpts(''); setConsent(false); setRisk(false)
      router.reload({ only: ['batches'] })
    } catch (ex) { setErr(ex.message) } finally { setBusy(false) }
  }

  return (
    <form className="card" onSubmit={submit}>
      <div className="grid form-grid">
        <div className="field">
          <label htmlFor="b-inst">Instância</label>
          <select id="b-inst" value={target} onChange={(e) => setInstance(e.target.value)}>
            {connected.length === 0 && <option value="">Nenhuma instância conectada</option>}
            {instances.map((i) => (
              <option key={i.name} value={i.name} disabled={i.status !== 'open'}>
                {i.name}{i.status !== 'open' ? ' (desconectada)' : ''}
              </option>
            ))}
          </select>
          {connected.length === 0 && <div className="help">Conecte uma instância no Painel para enviar.</div>}
        </div>
        <div className="field" style={{ gridColumn: '1 / -1' }}>
          <label htmlFor="b-text">Mensagem</label>
          <textarea id="b-text" rows={4} value={text} onChange={(e) => setText(e.target.value)}
            placeholder={'Oi {{nome}}, seu pedido saiu para entrega.'} />
          <div className="help">Use {'{{variavel}}'} para personalizar. Cada variável precisa de valor em todos os destinatários.</div>
        </div>
        <div className="field" style={{ gridColumn: '1 / -1' }}>
          <label htmlFor="b-rcpt">Destinatários</label>
          <textarea id="b-rcpt" rows={6} className="mono" value={rcpts} onChange={(e) => setRcpts(e.target.value)}
            placeholder={'5511999999999, nome=Ana\n5511988887777, nome=Bruno'} spellCheck={false} />
          <div className="help" aria-live="polite">
            Um por linha: número, depois variáveis como nome=Ana. {fmtNum(parsed.list.length)} válido(s)
            {parsed.invalid > 0 && <span style={{ color: 'var(--bad)' }}> · {parsed.invalid} linha(s) inválida(s) serão ignoradas</span>}
          </div>
        </div>
      </div>

      <fieldset className="safe">
        <legend>Proteções contra spam e banimento</legend>
        <label className="switch-row">
          <span className="switch">
            <input type="checkbox" role="switch" checked={safeguards} onChange={(e) => setSafeguards(e.target.checked)} />
            <span className="track" aria-hidden="true" />
          </span>
          <span>
            <strong>{safeguards ? 'Ativadas' : 'Desativadas'}</strong>
            <span className="muted"> · recomendado manter ativadas</span>
          </span>
        </label>
        {safeguards ? (
          <ul className="policy">{policySummary(policy).map((t) => <li key={t}><ShieldCheck size={14} aria-hidden="true" />{t}</li>)}</ul>
        ) : (
          <div className="alert warn" role="alert">
            <ShieldOff size={18} aria-hidden="true" />
            <div>
              Sem pausas, limites nem parada automática. Enviar rápido ou em volume para quem não esperava
              pode restringir ou banir o número. Os contatos da lista de exclusão continuam sendo ignorados.
              <div className="field" style={{ marginTop: 12, maxWidth: 260 }}>
                <label htmlFor="b-delay">Intervalo fixo entre mensagens (ms)</label>
                <input id="b-delay" type="number" min={0} max={60000} value={delayMs} onChange={(e) => setDelayMs(e.target.value)} />
              </div>
              <label className="check" style={{ marginTop: 12 }}>
                <input type="checkbox" checked={risk} onChange={(e) => setRisk(e.target.checked)} />
                <span>Entendo os riscos e assumo a responsabilidade por qualquer restrição ou banimento.</span>
              </label>
            </div>
          </div>
        )}
      </fieldset>

      <label className="check" style={{ marginTop: 16 }}>
        <input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} />
        <span>Confirmo que todos os destinatários aceitaram receber estas mensagens.</span>
      </label>

      {err && <div className="alert" role="alert" style={{ marginTop: 14 }}><AlertTriangle size={18} aria-hidden="true" />{err}</div>}
      {result && (
        <div className="alert ok" role="status" style={{ marginTop: 14 }}>
          <Send size={18} aria-hidden="true" />
          <div>
            Lote iniciado com {result.batch.counts.total} destinatário(s).
            {result.estimateSeconds[1] > 0 && ` Duração estimada: ${fmtDuration(result.estimateSeconds[0])} a ${fmtDuration(result.estimateSeconds[1])}.`}
            {result.skipped.length > 0 && <div>{result.skipped.length} ignorado(s): {result.skipped.map((s) => `${s.number} (${s.reason === 'duplicate' ? 'repetido' : 'inválido'})`).join(', ')}</div>}
            {result.warnings.map((w) => <div key={w}>{w}</div>)}
          </div>
        </div>
      )}

      <div className="row" style={{ marginTop: 16 }}>
        <button className="btn" disabled={!ready || busy}>
          {busy ? <RefreshCw size={16} className="spin" /> : <Send size={16} />} Iniciar lote
        </button>
      </div>
    </form>
  )
}

function fmtDuration(s) {
  if (s < 60) return `${s}s`
  const m = Math.round(s / 60)
  return m < 90 ? `${m} min` : `${Math.round(m / 6) / 10} h`
}

function BatchCard({ b }) {
  const [open, setOpen] = useState(false)
  const [detail, setDetail] = useState(null)
  const [busy, setBusy] = useState(false)
  const c = b.counts
  const done = c.sent + c.failed + c.skipped
  const pct = c.total ? Math.round((done / c.total) * 100) : 0

  const load = useCallback(
    () => api('GET', `/message/batch/${b.instance}/${b.id}`).then(setDetail).catch(() => {}),
    [b.instance, b.id],
  )
  // an open detail follows the batch while the page polls
  useEffect(() => { if (open) load() }, [open, load, b.status, c.sent, c.failed, c.skipped])
  const toggle = () => setOpen((o) => !o)
  const cancel = async () => {
    setBusy(true)
    try { await api('DELETE', `/message/batch/${b.instance}/${b.id}`); router.reload({ only: ['batches'] }) } finally { setBusy(false) }
  }

  return (
    <motion.article layout className="card hover batch" aria-label={`Lote ${b.id.slice(0, 8)}`}
      initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.22 }}>
      <div className="row between">
        <div className="row" style={{ gap: 10 }}>
          <h3 className="mono" style={{ fontSize: 15 }}>{b.id.slice(0, 8)}</h3>
          <span className="muted">{b.instance}</span>
          <span className={`badge s-${b.status}`}>{STATUS[b.status]}</span>
          {!b.safeguards && <span className="badge no-dot" style={{ color: 'var(--warn)' }}><ShieldOff size={12} aria-hidden="true" />sem proteções</span>}
        </div>
        <span className="muted num">{new Date(b.createdAt).toLocaleString('pt-BR')}</span>
      </div>

      <div className="progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-label="Progresso do lote">
        <span style={{ width: `${pct}%` }} />
      </div>
      <div className="row between" style={{ marginTop: 8 }}>
        <span className="num muted">
          {fmtNum(c.sent)} enviadas · {fmtNum(c.failed)} falhas · {fmtNum(c.skipped)} ignoradas · {fmtNum(c.pending)} pendentes de {fmtNum(c.total)}
        </span>
        <div className="row">
          {ACTIVE.has(b.status) && (
            <button className="btn danger sm" onClick={cancel} disabled={busy}><X size={14} /> Cancelar</button>
          )}
          <button className="btn ghost sm" aria-expanded={open} onClick={toggle}>
            Detalhes <motion.span animate={{ rotate: open ? 180 : 0 }} style={{ display: 'inline-flex' }}><ChevronDown size={14} /></motion.span>
          </button>
        </div>
      </div>
      {b.reason && <div className={`alert ${b.status === 'halted' ? '' : 'warn'}`} style={{ marginTop: 12 }}><AlertTriangle size={16} aria-hidden="true" />{b.reason}</div>}

      <AnimatePresence initial={false}>
        {open && (
          <motion.div key="d" style={{ overflow: 'hidden' }} initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }} transition={{ duration: 0.22 }}>
            <div className="row" style={{ margin: '12px 0 6px' }}>
              <button className="btn ghost sm" onClick={load}><RefreshCw size={14} /> Atualizar</button>
            </div>
            <div className="rtable">
              <table className="params">
                <thead><tr><th>Número</th><th>Situação</th><th>Detalhe</th></tr></thead>
                <tbody>
                  {(detail?.recipients ?? []).map((r) => (
                    <tr key={r.number}>
                      <td className="mono">{r.number}</td>
                      <td><span className={`r-${r.status}`}>{RSTATUS[r.status]}</span></td>
                      <td className="muted">{r.detail ?? (r.messageId ? <span className="mono">{r.messageId}</span> : '')}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </motion.article>
  )
}

function OptOut({ numbers }) {
  const [text, setText] = useState('')
  const [err, setErr] = useState(null)
  const add = async (e) => {
    e.preventDefault(); setErr(null)
    const list = text.split(/[\s,;]+/).filter(Boolean)
    try {
      const res = await api('POST', '/contacts/optout', { numbers: list })
      if (res.invalid.length) setErr(`Inválido(s): ${res.invalid.join(', ')}`)
      else setText('')
      router.reload({ only: ['optout'] })
    } catch (ex) { setErr(ex.message) }
  }
  const remove = async (n) => {
    if (!confirm(`Remover ${n} da lista? Só faça isso com o consentimento da pessoa.`)) return
    await api('DELETE', `/contacts/optout/${n}`).catch(() => {})
    router.reload({ only: ['optout'] })
  }
  return (
    <div className="card">
      <p className="muted" style={{ marginTop: 0 }}>
        Quem responde “parar”, “sair”, “stop”, “cancelar” ou “descadastrar” entra aqui sozinho e deixa de receber lotes.
      </p>
      <form className="row" style={{ alignItems: 'flex-end' }} onSubmit={add}>
        <div className="field" style={{ flex: 1, minWidth: 220 }}>
          <label htmlFor="oo">Adicionar números</label>
          <input id="oo" value={text} onChange={(e) => setText(e.target.value)} placeholder="5511999999999, 5511988887777" autoComplete="off" />
        </div>
        <button className="btn" disabled={!text.trim()}><Plus size={16} /> Adicionar</button>
      </form>
      {err && <div className="alert" role="alert" style={{ marginTop: 12 }}><AlertTriangle size={16} aria-hidden="true" />{err}</div>}
      {numbers.length > 0 ? (
        <ul className="chips">
          {numbers.map((n) => (
            <li key={n} className="mono">{n}
              <button aria-label={`Remover ${n}`} onClick={() => remove(n)}><Trash2 size={13} /></button>
            </li>
          ))}
        </ul>
      ) : <div className="muted" style={{ marginTop: 12 }}>Nenhum número na lista.</div>}
    </div>
  )
}

export default function Batches({ instances, batches, optout, policy }) {
  usePoll(2000, { only: ['batches', 'instances'] })
  return (
    <Layout>
      <div className="page-head">
        <div>
          <h1>Lotes</h1>
          <p>Envio de mensagens em massa, em segundo plano e com proteções ligadas por padrão.</p>
        </div>
      </div>

      <section aria-labelledby="novo">
        <div className="section-title"><Send size={18} aria-hidden="true" /><h2 id="novo">Novo lote</h2></div>
        <NewBatch instances={instances} policy={policy} />
      </section>

      <section className="section" aria-labelledby="lista">
        <div className="section-title"><ShieldCheck size={18} aria-hidden="true" /><h2 id="lista">Lotes recentes</h2></div>
        {batches.length === 0 ? (
          <div className="card empty"><Send size={28} aria-hidden="true" /><div>Nenhum lote ainda. Crie o primeiro acima.</div></div>
        ) : (
          <div className="grid" style={{ gap: 16 }}>{batches.map((b) => <BatchCard key={b.id} b={b} />)}</div>
        )}
      </section>

      <section className="section" aria-labelledby="oo-t">
        <div className="section-title"><ShieldOff size={18} aria-hidden="true" /><h2 id="oo-t">Lista de exclusão</h2></div>
        <OptOut numbers={optout} />
      </section>
    </Layout>
  )
}
