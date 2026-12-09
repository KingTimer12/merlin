import { BookOpen, KeyRound, MessageSquare, Gauge, Smartphone, Webhook } from 'lucide-react'
import Layout from '../components/Layout'
import { CopyButton } from '../components/ui'

const GROUPS = [
  {
    id: 'instancias', title: 'Instâncias', icon: Smartphone,
    routes: [
      {
        id: 'create', method: 'POST', path: '/instance/create', auth: 'global',
        desc: 'Cria uma instância (um número de WhatsApp). Com qrcode: true já inicia a conexão; com number, gera código de pareamento em vez de QR.',
        params: [
          ['instanceName', 'string', 'sim', 'Nome único, [A-Za-z0-9_-], até 64.'],
          ['token', 'string', 'não', 'Token próprio da instância. Gerado se omitido.'],
          ['qrcode', 'boolean', 'não', 'Inicia a conexão e gera o QR.'],
          ['number', 'string', 'não', 'Telefone com DDI (5511999999999) para pareamento por código.'],
          ['webhook', 'string | {url}', 'não', 'URL que recebe os eventos desta instância.'],
        ],
        body: { instanceName: 'suporte-01', qrcode: true, webhook: 'https://meu-app.com/wa' },
        res: { instance: { instanceName: 'suporte-01', connectionStatus: 'connecting', number: null, webhook: 'https://meu-app.com/wa' }, hash: '4f1c…e9' },
      },
      {
        id: 'fetch', method: 'GET', path: '/instance/fetchInstances', auth: 'global',
        desc: 'Lista todas as instâncias e o estado de conexão de cada uma.',
        res: [{ instanceName: 'suporte-01', connectionStatus: 'open', number: null, webhook: null }],
      },
      {
        id: 'connect', method: 'GET', path: '/instance/connect/{instance}', auth: 'instância',
        desc: 'Inicia (ou retoma) a conexão e devolve o QR em texto. Passe ?number=55… para receber um código de 8 caracteres. Aguarda até 3s pelo primeiro QR.',
        res: { code: '2@b21F1gUHSM2S00Pz…', pairingCode: null, state: 'connecting' },
      },
      {
        id: 'state', method: 'GET', path: '/instance/connectionState/{instance}', auth: 'instância',
        desc: 'Estado atual: open, connecting ou close.',
        res: { instance: { instanceName: 'suporte-01', state: 'open' } },
      },
      { id: 'restart', method: 'POST', path: '/instance/restart/{instance}', auth: 'instância', desc: 'Derruba e reabre o socket mantendo a sessão.', res: { status: 'SUCCESS' } },
      { id: 'logout', method: 'DELETE', path: '/instance/logout/{instance}', auth: 'instância', desc: 'Desvincula o aparelho e apaga a sessão local. A instância continua existindo.', res: { status: 'SUCCESS', error: false } },
      { id: 'delete', method: 'DELETE', path: '/instance/delete/{instance}', auth: 'global', desc: 'Faz logout e remove a instância de vez.', res: { status: 'SUCCESS', error: false } },
    ],
  },
  {
    id: 'mensagens', title: 'Mensagens', icon: MessageSquare,
    routes: [
      {
        id: 'send-text', method: 'POST', path: '/message/sendText/{instance}', auth: 'instância',
        desc: 'Envia texto para um número ou JID (grupo: 1203…@g.us). A instância precisa estar open.',
        params: [
          ['number', 'string', 'sim', 'DDI+DDD+número (5511999999999) ou JID completo.'],
          ['text', 'string', 'sim', 'Conteúdo da mensagem.'],
        ],
        body: { number: '5511999999999', text: 'Olá! Sua encomenda saiu para entrega ✨' },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-buttons', method: 'POST', path: '/message/sendButtons/{instance}', auth: 'instância',
        desc: 'Mensagem com até 3 botões de resposta. Atenção: o WhatsApp restringe botões em contas comuns; podem não aparecer em alguns aparelhos.',
        params: [
          ['number', 'string', 'sim', 'Destino.'],
          ['title', 'string', 'não', 'Cabeçalho.'],
          ['description', 'string', 'sim', 'Corpo da mensagem.'],
          ['footer', 'string', 'não', 'Rodapé.'],
          ['buttons[]', '{type, displayText, id}', 'sim', '1 a 3 botões. type: "reply".'],
        ],
        body: { number: '5511999999999', title: 'Pedido #123', description: 'Confirma a entrega amanhã?', footer: 'Loja X',
          buttons: [{ type: 'reply', displayText: 'Sim', id: 'yes' }, { type: 'reply', displayText: 'Não', id: 'no' }] },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-list', method: 'POST', path: '/message/sendList/{instance}', auth: 'instância',
        desc: 'Menu de opções em seções (seleção única). Mesma restrição dos botões em contas comuns.',
        params: [
          ['number', 'string', 'sim', 'Destino.'],
          ['title', 'string', 'sim', 'Título.'],
          ['description', 'string', 'sim', 'Texto.'],
          ['buttonText', 'string', 'sim', 'Texto do botão que abre o menu.'],
          ['footerText', 'string', 'não', 'Rodapé.'],
          ['sections[]', '{title, rows[{title, description, rowId}]}', 'sim', 'Seções e linhas.'],
        ],
        body: { number: '5511999999999', title: 'Atendimento', description: 'Escolha um assunto', buttonText: 'Ver opções', footerText: 'Loja X',
          sections: [{ title: 'Pedidos', rows: [{ title: 'Rastrear', description: 'Status da entrega', rowId: 'track' }, { title: 'Cancelar', rowId: 'cancel' }] }] },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-poll', method: 'POST', path: '/message/sendPoll/{instance}', auth: 'instância',
        desc: 'Enquete com múltipla escolha. Funciona em todas as contas. Os votos chegam pelo webhook messages.upsert.',
        params: [
          ['number', 'string', 'sim', 'Destino.'],
          ['name', 'string', 'sim', 'Pergunta.'],
          ['values', 'string[]', 'sim', '2 a 12 opções.'],
          ['selectableCount', 'number', 'não', 'Quantas opções podem ser marcadas. 0 = todas, padrão 1.'],
        ],
        body: { number: '5511999999999', name: 'Melhor horário?', selectableCount: 2, values: ['Manhã', 'Tarde', 'Noite'] },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-location', method: 'POST', path: '/message/sendLocation/{instance}', auth: 'instância',
        desc: 'Envia um ponto no mapa.',
        params: [
          ['number', 'string', 'sim', 'Destino.'],
          ['latitude', 'number', 'sim', '-90 a 90.'],
          ['longitude', 'number', 'sim', '-180 a 180.'],
          ['name', 'string', 'não', 'Nome do local.'],
          ['address', 'string', 'não', 'Endereço.'],
        ],
        body: { number: '5511999999999', name: 'Loja X', address: 'Av. Paulista, 1000', latitude: -23.5614, longitude: -46.6559 },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-contact', method: 'POST', path: '/message/sendContact/{instance}', auth: 'instância',
        desc: 'Envia um ou mais cartões de contato (vCard).',
        params: [
          ['number', 'string', 'sim', 'Destino.'],
          ['contact[]', '{fullName, phoneNumber, organization, email, url}', 'sim', 'fullName obrigatório. wuid aceito no lugar de phoneNumber.'],
        ],
        body: { number: '5511999999999', contact: [{ fullName: 'Suporte Loja X', phoneNumber: '5511988887777', organization: 'Loja X' }] },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
      {
        id: 'send-reaction', method: 'POST', path: '/message/sendReaction/{instance}', auth: 'instância',
        desc: 'Reage a uma mensagem. Use a key retornada no envio ou recebida no webhook. reaction vazio remove a reação.',
        params: [
          ['key', '{remoteJid, fromMe, id, participant?}', 'sim', 'Mensagem alvo. participant só em grupos.'],
          ['reaction', 'string', 'sim', 'Emoji.'],
        ],
        body: { key: { remoteJid: '5511999999999@s.whatsapp.net', fromMe: false, id: '3EB0A1B2C3D4' }, reaction: '👍' },
        res: { key: { id: '3EB0A1B2C3D4', remoteJid: '5511999999999@s.whatsapp.net', fromMe: true }, status: 'PENDING' },
      },
    ],
  },
  {
    id: 'observabilidade', title: 'Observabilidade', icon: Gauge,
    routes: [
      {
        id: 'metrics', method: 'GET', path: '/merlin/metrics', auth: 'global',
        desc: 'CPU e memória do processo, contadores de mensagens e webhooks, e histórico dos últimos 2 minutos (amostra a cada 2s).',
        res: { uptimeSecs: 3600, cpu: 1.4, rss: 23068672, sent: 120, sendFailed: 1, received: 340, webhooksOk: 460, webhooksFailed: 0, webhooksDropped: 0, history: ['…'] },
      },
      {
        id: 'logs', method: 'GET', path: '/merlin/logs?instance=&limit=100', auth: 'global ou instância',
        desc: 'Últimas mensagens trafegadas (até 500 em memória), com a requisição enviada ao WhatsApp e o retorno.',
        res: [{ id: 42, ts: 1765280000000, instance: 'suporte-01', direction: 'out', kind: 'text', jid: '5511999999999@s.whatsapp.net', ok: true, latencyMs: 180, request: { number: '5511999999999', text: 'Olá!' }, response: { status: 'PENDING' } }],
      },
    ],
  },
]

const EVENTS = [
  ['qrcode.updated', 'Novo QR disponível.', { qrcode: '2@…' }],
  ['pairingcode.updated', 'Código de pareamento gerado.', { pairingCode: 'ABCD-1234' }],
  ['connection.update', 'Conectou ou caiu.', { state: 'open' }],
  ['messages.upsert', 'Mensagem recebida (ou enviada por outro aparelho).', { key: { id: '…', remoteJid: '5511…@s.whatsapp.net', fromMe: false }, isGroup: false, text: 'oi' }],
]

const j = (v) => JSON.stringify(v, null, 2)

function curl(base, r) {
  const path = r.path.replace('{instance}', 'suporte-01').replace('?instance=&limit=100', '?limit=50')
  const lines = [`curl -X ${r.method} '${base}${path}'`, `  -H 'apikey: SUA_CHAVE'`]
  if (r.body) lines.push(`  -H 'content-type: application/json'`, `  -d '${JSON.stringify(r.body)}'`)
  return lines.join(' \\\n')
}

function Code({ children, label }) {
  return (
    <div className="code-wrap">
      {label && <div className="label-xs">{label}</div>}
      <pre className="json">{children}</pre>
      <CopyButton text={children} />
    </div>
  )
}

export default function Docs({ authed }) {
  const base = typeof window !== 'undefined' ? window.location.origin : 'http://localhost:8080'
  return (
    <Layout authed={authed}>
      <div className="page-head">
        <div>
          <h1>Documentação da API</h1>
          <p>Referência da API, compatível com as rotas principais da Evolution API.</p>
        </div>
      </div>

      <div className="docs">
        <nav className="toc" aria-label="Sumário">
          <div className="toc-h">Começo</div>
          <a href="#auth"><KeyRound size={14} /> Autenticação</a>
          <a href="#rapido"><BookOpen size={14} /> Guia rápido</a>
          {GROUPS.map((g) => (
            <div key={g.id} style={{ display: 'contents' }}>
              <div className="toc-h">{g.title}</div>
              {g.routes.map((r) => (
                <a key={r.id} href={`#${r.id}`}><span className={`method m-${r.method}`}>{r.method === 'DELETE' ? 'DEL' : r.method}</span> <span className="mono" style={{ fontSize: 12 }}>{r.path.split('/').filter(Boolean).slice(-2).join('/').split('?')[0]}</span></a>
              ))}
            </div>
          ))}
          <div className="toc-h">Eventos</div>
          <a href="#webhooks"><Webhook size={14} /> Webhooks</a>
        </nav>

        <div>
          <section id="auth" className="card endpoint">
            <h2>Autenticação</h2>
            <p>Toda requisição leva o header <code>apikey</code>. Aceita a <strong>chave global</strong> (<code>MERLIN_API_KEY</code>) ou o <strong>token da instância</strong> — este só vale nas rotas daquela instância. Dê o token, não a chave global, a cada cliente.</p>
            <Code>{`apikey: SUA_CHAVE`}</Code>
            <p className="muted" style={{ fontSize: 14 }}>Erros seguem o formato <code>{'{ status, error, response: { message: [...] } }'}</code>: 401 sem chave válida, 404 instância inexistente, 400 instância desconectada ou corpo inválido.</p>
          </section>

          <section id="rapido" className="card endpoint">
            <h2>Guia rápido: do zero à primeira mensagem</h2>
            <p>1. Crie a instância e peça o QR.</p>
            <Code>{curl(base, GROUPS[0].routes[0])}</Code>
            <p>2. Escaneie o QR no painel (ou renderize o campo <code>code</code> de <code>/instance/connect</code>). Aguarde <code>state: "open"</code>.</p>
            <p>3. Envie.</p>
            <Code>{curl(base, GROUPS[1].routes[0])}</Code>
            <p>4. Receba respostas pelo webhook <code>messages.upsert</code>.</p>
          </section>

          {GROUPS.map((g) => (
            <div key={g.id} className="section">
              <div className="section-title"><g.icon size={18} aria-hidden="true" /><h2>{g.title}</h2></div>
              {g.routes.map((r) => (
                <section key={r.id} id={r.id} className="card endpoint">
                  <h3><span className={`method m-${r.method}`}>{r.method}</span>{r.path}</h3>
                  <p>{r.desc} <span className="muted">Autenticação: {r.auth}.</span></p>
                  {r.params && (
                    <table className="params">
                      <thead><tr><th>Campo</th><th>Tipo</th><th>Obrigatório</th><th>Descrição</th></tr></thead>
                      <tbody>{r.params.map(([n, t, req, d]) => (
                        <tr key={n}><td className="mono">{n}</td><td className="mono muted">{t}</td><td>{req}</td><td>{d}</td></tr>
                      ))}</tbody>
                    </table>
                  )}
                  <div className="grid" style={{ gridTemplateColumns: 'repeat(auto-fit, minmax(280px, 1fr))' }}>
                    <Code label="Requisição">{curl(base, r)}</Code>
                    <Code label="Resposta">{j(r.res)}</Code>
                  </div>
                </section>
              ))}
            </div>
          ))}

          <section id="webhooks" className="section endpoint">
            <div className="section-title"><Webhook size={18} aria-hidden="true" /><h2>Webhooks</h2></div>
            <div className="card">
              <p>Defina <code>webhook</code> na criação da instância ou <code>MERLIN_WEBHOOK_URL</code> para todas. O Merlin faz <code>POST</code> JSON neste formato:</p>
              <Code>{j({ event: 'messages.upsert', instance: 'suporte-01', date_time: 1765280000000, data: { '…': '…' } })}</Code>
              <table className="params" style={{ marginTop: 16 }}>
                <thead><tr><th>Evento</th><th>Quando</th><th>data</th></tr></thead>
                <tbody>{EVENTS.map(([e, w, d]) => (
                  <tr key={e}><td className="mono gold">{e}</td><td>{w}</td><td><code>{JSON.stringify(d)}</code></td></tr>
                ))}</tbody>
              </table>
              <p className="muted" style={{ fontSize: 14 }}>Entrega assíncrona com fila de 65 536 eventos; se ela lotar, eventos são descartados (contados em <code>webhooksDropped</code>) para nunca travar o WhatsApp. Responda 2xx rápido e processe em segundo plano.</p>
            </div>
          </section>
        </div>
      </div>
    </Layout>
  )
}
