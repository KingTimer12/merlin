import { Link, router, usePoll } from '@inertiajs/react'
import {
  Activity, AlertTriangle, ArrowDownLeft, ArrowUpRight, Cpu, Hourglass, KeyRound, Link2, LogOut,
  MemoryStick, Plus, RefreshCw, Gauge, Inbox, ScrollText, Smartphone, Trash2, Webhook,
} from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { useMemo, useState } from 'react'
import Layout from '../components/Layout'
import { api, CopyButton, fmtBytes, fmtNum, fmtUptime, LogRow, Stagger, Stat } from '../components/ui'

const STATE_LABEL = { open: 'conectada', connecting: 'conectando', close: 'desconectada' }

export default function Dashboard({ instances, metrics: m, logs }) {
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(null)
  const [err, setErr] = useState(null)
  usePoll(2000, { only: ['instances', 'metrics', 'logs'] })

  // messages per 2s sample → per minute rate
  const rate = useMemo(() => {
    const h = m.history
    const d = (k) => h.slice(1).map((s, i) => Math.max(0, s[k] - h[i][k]) * 30)
    return { sent: d('sent'), received: d('received') }
  }, [m.history])
  const last = (a) => (a.length ? a[a.length - 1] : 0)

  const run = (key, fn) => async () => {
    setErr(null); setBusy(key)
    try { await fn(); router.reload({ only: ['instances'] }) } catch (e) { setErr(e.message) } finally { setBusy(null) }
  }

  const create = run('create', async () => { await api('POST', '/instance/create', { instanceName: name, qrcode: true }); setName('') })
  const valid = /^[A-Za-z0-9_-]{1,64}$/.test(name)

  return (
    <Layout>
      <div className="page-head">
        <div>
          <h1>Painel</h1>
          <p>Instâncias, consumo e mensagens em tempo real · atualiza a cada 2s</p>
        </div>
        <span className="badge s-open"><Activity size={12} /> online há {fmtUptime(m.uptimeSecs)}</span>
      </div>

      <section aria-labelledby="consumo">
        <div className="section-title"><Gauge size={18} aria-hidden="true" /><h2 id="consumo">Consumo</h2></div>
        <Stagger className="grid stats">
          <Stat id="sp-cpu" icon={Cpu} label="CPU do processo" value={m.cpu} format={(n) => `${n.toFixed(1)}%`}
            hint={`${m.threads} núcleos disponíveis`} spark={m.history.map((s) => s.cpu)} color="var(--violet)" />
          <Stat id="sp-mem" icon={MemoryStick} label="Memória (RSS)" value={m.rss} format={fmtBytes}
            hint="residente" spark={m.history.map((s) => s.rss)} color="var(--gold)" />
          <Stat id="sp-out" icon={ArrowUpRight} label="Enviadas" value={m.sent}
            hint={`${fmtNum(last(rate.sent))}/min agora · ${fmtNum(m.sendFailed)} falhas`} spark={rate.sent} color="var(--violet)" />
          <Stat id="sp-in" icon={ArrowDownLeft} label="Recebidas" value={m.received}
            hint={`${fmtNum(last(rate.received))}/min agora`} spark={rate.received} color="var(--teal)" />
          <Stat icon={Webhook} label="Webhooks entregues" value={m.webhooksOk}
            hint={`${fmtNum(m.webhooksFailed)} falharam · ${fmtNum(m.webhooksDropped)} descartados`} color="var(--teal)" />
          <Stat icon={Smartphone} label="Instâncias" value={`${instances.filter((i) => i.view.connectionStatus === 'open').length}/${instances.length}`}
            hint="conectadas / total" />
        </Stagger>
      </section>

      <section className="section" aria-labelledby="inst">
        <div className="row between" style={{ marginBottom: 14 }}>
          <div className="section-title" style={{ margin: 0 }}><Smartphone size={18} aria-hidden="true" /><h2 id="inst">Instâncias</h2></div>
        </div>
        <form className="card" onSubmit={(e) => { e.preventDefault(); valid && create() }}>
          <div className="row" style={{ alignItems: 'flex-end' }}>
            <div className="field" style={{ flex: 1, minWidth: 220 }}>
              <label htmlFor="iname">Nova instância</label>
              <input id="iname" placeholder="ex.: suporte-01" value={name} autoComplete="off"
                onChange={(e) => setName(e.target.value)} aria-describedby="iname-help" />
            </div>
            <button className="btn" disabled={!valid || busy === 'create'}>
              {busy === 'create' ? <RefreshCw size={16} className="spin" /> : <Plus size={16} />} Criar instância
            </button>
          </div>
          <div id="iname-help" className="help muted" style={{ fontSize: 12, marginTop: 6 }}>Letras, números, - e _ (até 64).</div>
        </form>
        {err && <div className="alert" role="alert" style={{ marginTop: 12 }}><AlertTriangle size={18} />{err}</div>}

        {instances.length === 0 ? (
          <div className="card empty" style={{ marginTop: 16 }}>
            <Inbox size={28} aria-hidden="true" /><div>Nenhuma instância ainda. Crie a primeira acima.</div>
          </div>
        ) : (
          <div className="grid insts" style={{ marginTop: 16 }}>
            <AnimatePresence initial={false} mode="popLayout">
            {instances.map(({ view, qrSvg, pairingCode, token }) => {
              const n = view.instanceName
              const st = view.connectionStatus
              return (
                <motion.article layout className="card hover" key={n} aria-label={`Instância ${n}`}
                  initial={{ opacity: 0, scale: 0.97 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: 0.97 }}
                  transition={{ duration: 0.22, ease: [0.2, 0.8, 0.2, 1] }}>
                  <div className="row between">
                    <h3 style={{ fontFamily: 'var(--font-body)', fontWeight: 600 }}>{n}</h3>
                    <span className={`badge s-${st}`}>{STATE_LABEL[st]}</span>
                  </div>
                  <div className="token" style={{ marginTop: 10 }}>
                    <KeyRound size={14} aria-hidden="true" /><span style={{ flex: 1 }}>{token}</span>
                    <CopyButton text={token} label="Token" />
                  </div>

                  {st !== 'open' && (pairingCode || qrSvg) && (
                    <div style={{ marginTop: 16, display: 'grid', justifyItems: 'center', gap: 10 }}>
                      {pairingCode && <div className="stat-value gold mono" aria-label="Código de pareamento">{pairingCode}</div>}
                      {qrSvg && <div className="qr" role="img" aria-label="QR code de pareamento" dangerouslySetInnerHTML={{ __html: qrSvg }} />}
                      <div className="muted" style={{ fontSize: 13, textAlign: 'center' }}>WhatsApp › Aparelhos conectados › Conectar aparelho</div>
                    </div>
                  )}
                  {st === 'connecting' && !qrSvg && !pairingCode && (
                    <div className="row muted" style={{ marginTop: 16 }}><Hourglass size={16} /> Gerando QR…</div>
                  )}

                  <div className="row" style={{ marginTop: 16 }}>
                    {st !== 'open' && (
                      <button className="btn sm" disabled={busy === `c-${n}`} onClick={run(`c-${n}`, () => api('GET', `/instance/connect/${n}`))}>
                        <Link2 size={14} /> Conectar
                      </button>
                    )}
                    <Link className="btn ghost sm" href={`/logs?instance=${n}`}><ScrollText size={14} /> Logs</Link>
                    <span style={{ flex: 1 }} />
                    <button className="btn ghost sm" disabled={busy === `l-${n}`} onClick={run(`l-${n}`, () => api('DELETE', `/instance/logout/${n}`))}>
                      <LogOut size={14} /> Logout
                    </button>
                    <button className="btn danger sm" aria-label={`Excluir ${n}`} disabled={busy === `d-${n}`}
                      onClick={run(`d-${n}`, async () => { if (confirm(`Excluir a instância "${n}"? A sessão será desfeita.`)) await api('DELETE', `/instance/delete/${n}`) })}>
                      <Trash2 size={14} />
                    </button>
                  </div>
                </motion.article>
              )
            })}
            </AnimatePresence>
          </div>
        )}
      </section>

      <section className="section" aria-labelledby="recent">
        <div className="row between" style={{ marginBottom: 14 }}>
          <div className="section-title" style={{ margin: 0 }}><ScrollText size={18} aria-hidden="true" /><h2 id="recent">Mensagens recentes</h2></div>
          <Link href="/logs" className="btn ghost sm">Ver todos os logs</Link>
        </div>
        <div className="card" style={{ padding: '6px 16px' }}>
          {logs.length === 0
            ? <div className="empty"><ScrollText size={28} aria-hidden="true" /><div>Nenhuma mensagem trafegou ainda.</div></div>
            : logs.map((e) => <LogRow key={e.id} e={e} />)}
        </div>
      </section>
    </Layout>
  )
}
