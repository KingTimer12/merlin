import { Link, router, usePage } from '@inertiajs/react'
import { BookOpen, LayoutDashboard, LogIn, LogOut, MessagesSquare, ScrollText, Send } from 'lucide-react'
import { motion, MotionConfig } from 'motion/react'

const NAV = [
  { href: '/', label: 'Painel', icon: LayoutDashboard },
  { href: '/batches', label: 'Lotes', icon: Send },
  { href: '/logs', label: 'Logs', icon: ScrollText },
  { href: '/docs', label: 'Documentação', icon: BookOpen },
]

export default function Layout({ children, authed = true }) {
  const { url } = usePage()
  const path = url.split('?')[0]
  return (
    <MotionConfig reducedMotion="user">
    <div className="shell">
      <a href="#main" className="skip">Pular para o conteúdo</a>
      <aside className="side" aria-label="Navegação principal">
        <Link href="/" className="brand" aria-label="Merlin, início">
          <span className="brand-mark" aria-hidden="true"><MessagesSquare size={18} /></span>
          <span>
            <div className="brand-name">Merlin</div>
            <div className="brand-sub">WhatsApp gateway</div>
          </span>
        </Link>
        <nav className="row" style={{ flexDirection: 'inherit', alignItems: 'stretch', gap: 4, flexWrap: 'nowrap' }}>
          {NAV.filter((n) => authed || n.href === '/docs').map(({ href, label, icon: Icon }) => (
            <Link key={href} href={href} className="nav-item" aria-current={path === href ? 'page' : undefined} aria-label={label}>
              {path === href && <motion.span layoutId="nav-pill" className="nav-pill" transition={{ type: 'spring', stiffness: 400, damping: 34 }} />}
              <Icon size={20} aria-hidden="true" /> <span>{label}</span>
            </Link>
          ))}
        </nav>
        <div className="side-foot">
          {authed ? (
            <button className="nav-item" style={{ width: '100%', background: 'none', border: 0, cursor: 'pointer', font: 'inherit' }}
              onClick={() => router.post('/logout')} aria-label="Sair">
              <LogOut size={20} aria-hidden="true" /> <span>Sair</span>
            </button>
          ) : (
            <Link href="/login" className="nav-item"><LogIn size={20} aria-hidden="true" /> <span>Entrar</span></Link>
          )}
        </div>
      </aside>
      <motion.main key={path} id="main" className="content" tabIndex={-1}
        initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.25, ease: [0.2, 0.8, 0.2, 1] }}>
        {children}
      </motion.main>
    </div>
    </MotionConfig>
  )
}
