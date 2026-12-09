# merlin

WhatsApp gateway in Rust, focused on performance, with an Evolution-API-compatible REST surface.

- **HTTP**: [ntex](https://github.com/ntex-rs/ntex), thread-per-core workers
- **WhatsApp**: [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust), running on its own multi-thread Tokio runtime with one SQLite store per instance
- **Dashboard**: [Inertia.js](https://github.com/inertiajs/inertia) (React) on a small server-side adapter (`src/http/inertia.rs`)
- Webhooks: bounded queue plus a pool of keep-alive HTTP senders, so the WA event loop never blocks
- mimalloc, LTO fat, `codegen-units=1`

## Run

```sh
cd frontend && npm install && npm run build && cd ..
MERLIN_API_KEY=secret cargo run --release
# dashboard: http://localhost:8080
```

| env | default |
|---|---|
| `MERLIN_API_KEY` | `change-me` (set this) |
| `MERLIN_BIND` | `0.0.0.0:8080` |
| `MERLIN_DATA_DIR` | `./data` |
| `MERLIN_WEBHOOK_URL` | global webhook (optional) |
| `MERLIN_HTTP_WORKERS` / `MERLIN_WA_THREADS` | CPU count |

## API (header `apikey`: global key or the instance token)

| method | route | body |
|---|---|---|
| POST | `/instance/create` | `{instanceName, token?, number?, qrcode?, webhook?}` |
| GET | `/instance/fetchInstances` | |
| GET | `/instance/connect/{name}?number=55...` | QR, or a pairing code when `number` is given |
| GET | `/instance/connectionState/{name}` | |
| POST | `/instance/restart/{name}` | |
| DELETE | `/instance/logout/{name}` | |
| DELETE | `/instance/delete/{name}` | |
| POST | `/message/sendText/{name}` | `{number, text}` |
| POST | `/message/sendButtons/{name}` | `{number, title?, description, footer?, buttons:[{type,displayText,id}]}` |
| POST | `/message/sendList/{name}` | `{number, title, description, buttonText, footerText?, sections:[{title, rows:[{title,description?,rowId}]}]}` |
| POST | `/message/sendPoll/{name}` | `{number, name, selectableCount?, values:[]}` |
| POST | `/message/sendLocation/{name}` | `{number, latitude, longitude, name?, address?}` |
| POST | `/message/sendContact/{name}` | `{number, contact:[{fullName, phoneNumber, organization?, email?, url?}]}` |
| POST | `/message/sendReaction/{name}` | `{key:{remoteJid, fromMe, id}, reaction}` |
| GET | `/merlin/metrics` | CPU/RSS, counters, 2-min history |
| GET | `/merlin/logs?instance=&limit=` | last 500 sent/received messages with request + WhatsApp response |

Dashboard pages: `/` (instances + consumption), `/logs` (message log), `/docs` (API reference, public).

Webhook events: `qrcode.updated`, `pairingcode.updated`, `connection.update`, `messages.upsert`.
