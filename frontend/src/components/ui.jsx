import { ArrowDownLeft, ArrowUpRight, Check, ChevronDown, Copy, XCircle } from 'lucide-react'
import { AnimatePresence, motion, useSpring, useTransform } from 'motion/react'
import { useEffect, useState } from 'react'

const EASE = [0.2, 0.8, 0.2, 1]

/** Number that springs to its new value (animate-ui "counting number" pattern). */
export function AnimatedNumber({ value, format = (n) => fmtNum(Math.round(n)) }) {
  const spring = useSpring(value, { stiffness: 120, damping: 24, mass: 0.6 })
  useEffect(() => { spring.set(value) }, [spring, value])
  const text = useTransform(spring, format)
  return <motion.span>{text}</motion.span>
}

/** Children fade/slide in one after another. */
export function Stagger({ as = 'div', className, children, delay = 0.04, ...rest }) {
  const C = motion[as]
  return (
    <C className={className} initial="hidden" animate="show" {...rest}
      variants={{ hidden: {}, show: { transition: { staggerChildren: delay } } }}>
      {children}
    </C>
  )
}
export const item = {
  hidden: { opacity: 0, y: 8 },
  show: { opacity: 1, y: 0, transition: { duration: 0.3, ease: EASE } },
}

export async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  })
  const json = await res.json().catch(() => ({}))
  if (!res.ok) throw new Error(json?.response?.message?.[0] ?? res.statusText)
  return json
}

export const fmtBytes = (b) => {
  if (!b) return '0 B'
  const u = ['B', 'KB', 'MB', 'GB']
  const i = Math.min(Math.floor(Math.log(b) / Math.log(1024)), 3)
  return `${(b / 1024 ** i).toFixed(i ? 1 : 0)} ${u[i]}`
}
export const fmtNum = (n) => new Intl.NumberFormat('pt-BR').format(n ?? 0)
export const fmtUptime = (s) => {
  const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60)
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m ${s % 60}s`
}
export const fmtTime = (ms) => new Date(ms).toLocaleTimeString('pt-BR')

/** Tiny area sparkline. Decorative; the number next to it carries the value. */
export function Spark({ data, color = 'var(--violet)', id }) {
  if (!data || data.length < 2) return null
  const max = Math.max(...data, 1e-9)
  const pts = data.map((v, i) => [(i / (data.length - 1)) * 100, 40 - (v / max) * 34])
  const line = pts.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(2)},${y.toFixed(2)}`).join('')
  return (
    <svg className="spark" viewBox="0 0 100 40" preserveAspectRatio="none" aria-hidden="true">
      <defs>
        <linearGradient id={id} x1="0" x2="0" y1="0" y2="1">
          <stop offset="0" stopColor={color} stopOpacity=".35" />
          <stop offset="1" stopColor={color} stopOpacity="0" />
        </linearGradient>
      </defs>
      <path d={`${line}L100,40L0,40Z`} fill={`url(#${id})`} />
      <path d={line} fill="none" stroke={color} strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
    </svg>
  )
}

export function Stat({ icon: Icon, label, value, format, hint, spark, color, id }) {
  return (
    <motion.div variants={item} className="card hover stat" style={{ paddingBottom: spark ? 48 : 20 }}>
      <div className="stat-label"><Icon size={16} aria-hidden="true" style={{ color: color ?? 'var(--gold)' }} />{label}</div>
      <div className="stat-value">{typeof value === 'number' ? <AnimatedNumber value={value} format={format} /> : value}</div>
      {hint && <div className="stat-hint">{hint}</div>}
      {spark && <Spark data={spark} color={color} id={id} />}
    </motion.div>
  )
}

export function CopyButton({ text, label = 'Copiar' }) {
  const [done, setDone] = useState(false)
  return (
    <button className="btn ghost sm copy" aria-label={done ? 'Copiado' : label}
      onClick={() => navigator.clipboard.writeText(text).then(() => { setDone(true); setTimeout(() => setDone(false), 1500) })}>
      {done ? <Check size={14} /> : <Copy size={14} />} {done ? 'Copiado' : label}
    </button>
  )
}

export function LogRow({ e }) {
  const [open, setOpen] = useState(false)
  const out = e.direction === 'out'
  const Dir = out ? ArrowUpRight : ArrowDownLeft
  const preview = out ? e.request?.text : e.response?.text
  return (
    <div className="log">
      <button aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className={`dir ${out ? 'dir-out' : 'dir-in'}`} title={out ? 'Enviada' : 'Recebida'}>
          <Dir size={16} aria-label={out ? 'Enviada' : 'Recebida'} />
        </span>
        <span className="mono muted hide-sm">{fmtTime(e.ts)} · {e.instance}</span>
        <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          <span className="mono" style={{ color: 'var(--fg-2)' }}>{e.jid.split('@')[0]}</span>
          {preview && <span className="muted"> — {preview}</span>}
        </span>
        <span className="row hide-sm" style={{ gap: 8 }}>
          {e.latencyMs != null && <span className="mono muted num">{e.latencyMs} ms</span>}
          {e.ok ? <span className="badge s-open">ok</span> : <span className="badge no-dot" style={{ color: "var(--bad)" }}><XCircle size={12} aria-hidden="true" />erro</span>}
        </span>
        <motion.span animate={{ rotate: open ? 180 : 0 }} transition={{ duration: 0.2, ease: EASE }} style={{ display: 'inline-flex' }}>
          <ChevronDown size={16} aria-hidden="true" />
        </motion.span>
      </button>
      <AnimatePresence initial={false}>
      {open && (
        <motion.div key="d" style={{ overflow: 'hidden' }}
          initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }}
          transition={{ duration: 0.22, ease: EASE }}>
        <div className="log-detail">
          {out && (
            <div>
              <div className="label-xs">Requisição → WhatsApp</div>
              <pre className="json">{JSON.stringify(e.request, null, 2)}</pre>
            </div>
          )}
          <div style={out ? undefined : { gridColumn: '1 / -1' }}>
            <div className="label-xs">{out ? 'Retorno do WhatsApp' : 'Payload recebido'}</div>
            <pre className="json">{JSON.stringify(e.response, null, 2)}</pre>
          </div>
        </div>
        </motion.div>
      )}
      </AnimatePresence>
    </div>
  )
}
