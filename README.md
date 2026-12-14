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

## Using Docker

Run the published image:

```sh
docker run -d --name merlin \
  -p 8080:8080 \
  -e MERLIN_API_KEY="$(openssl rand -hex 16)" \
  -v merlin-data:/data \
  kingtimer12/merlin:latest
```

`MERLIN_API_KEY` must be at least 16 characters. Save it: it is the dashboard
password and the `apikey` header value.

Check that it works:

```sh
docker ps --filter name=merlin             # STATUS should be "Up"
docker logs merlin                         # startup lines, no errors
curl -i http://localhost:8080/login        # 200 OK
curl -i http://localhost:8080/merlin/metrics                   # 401 without a key
curl -i -H "apikey: <your key>" http://localhost:8080/merlin/metrics   # 200
```

Then open <http://localhost:8080>. Instance sessions and batches live in the
`merlin-data` volume, so they survive `docker rm` and image upgrades. To
upgrade: `docker pull kingtimer12/merlin:latest`, then `docker rm -f merlin` and run again.

With Compose (from a clone of this repo):

```sh
MERLIN_API_KEY=$(openssl rand -hex 16) docker compose up -d   # builds merlin:local
MERLIN_IMAGE=kingtimer12/merlin:0.1.0 MERLIN_API_KEY=... docker compose up -d  # published image
```

Behind a reverse proxy, also set `MERLIN_TRUSTED_PROXIES` to the proxy address
so login lockout and rate limits see the real client IP.

Distroless image (~19 MB compressed), non-root, amd64 and arm64. Tags `v*`
publish to Docker Hub (`.github/workflows/publish.yml`; needs `DOCKERHUB_USERNAME`
(repo variable or secret) and the secret `DOCKERHUB_TOKEN`).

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
| POST | `/message/sendMedia/{name}` | `{number, mediatype: image\|video\|audio\|ptt\|document, media: URL or base64, mimetype?, caption?, fileName?}` |
| POST | `/message/sendWhatsAppAudio/{name}` | `{number, audio: URL or base64}` (voice note, OGG/Opus, not transcoded) |
| POST | `/message/sendContact/{name}` | `{number, contact:[{fullName, phoneNumber, organization?, email?, url?}]}` |
| POST | `/message/sendReaction/{name}` | `{key:{remoteJid, fromMe, id}, reaction}` |
| POST | `/message/sendBatch/{name}` | `{consent, text, recipients:[number \| {number, vars}]}` (paced, capped, async) |
| GET | `/message/batch/{name}` · `/{id}` | list batches · status per recipient |
| DELETE | `/message/batch/{name}/{id}` | cancel |
| GET/POST | `/contacts/optout` · DELETE `/{number}` | opt-out list (global key) |
| GET | `/merlin/metrics` | CPU/RSS, counters, 2-min history |
| GET | `/merlin/logs?instance=&limit=` | last 500 sent/received messages with request + WhatsApp response |

Dashboard pages: `/` (instances + consumption), `/logs` (message log), `/docs` (API reference, public).

Webhook events: `qrcode.updated`, `pairingcode.updated`, `connection.update`, `messages.upsert`.

## Batch sending safeguards

`/message/sendBatch` is built to be slow and conservative. It reduces risk, it
does not remove it: WhatsApp restricts numbers mostly because recipients
report or block them, so only message people who opted in.

- Random 8–20s pause between messages and a 2–5 min break every 25 sent.
- Rolling caps per instance (counting every message it sends): 60/hour
  (waits automatically) and 250/day (halts the batch).
- New instances ramp up: 30/day on day 0, +30 each day, until the daily cap.
- Max 200 recipients per batch, one active batch per instance.
- Halts after 3 failures in a row, or if the instance disconnects.
- Opt-out list: numbers added by API, or automatically when someone replies
  "parar", "sair", "stop", "cancelar" or "descadastrar"; they are skipped.
- `consent: true` is required, `{{var}}` templates are validated up front
  (a missing value rejects the whole batch instead of sending a raw placeholder).
- Progress is saved to `data/merlin.kv` (a small append-only key-value log).
  After a restart, unfinished batches resume once the instance reconnects
  (halted if it does not within 5 min). The recipient being sent when the
  process died is marked failed, never re-sent, so a crash cannot duplicate a
  message. Batch sends from the last 24h still count toward the caps.
- The safeguards can be turned off per batch (`"safeguards": false` plus
  `"acknowledgeRisk": true`, or the switch on the dashboard's Lotes page). They
  are on by default. Opt-outs are still honoured with them off.

Tuning (floors apply: delay never below 1s):
`MERLIN_BATCH_MIN_DELAY_MS`, `MERLIN_BATCH_MAX_DELAY_MS`, `MERLIN_BATCH_HOURLY_CAP`,
`MERLIN_BATCH_DAILY_CAP`, `MERLIN_BATCH_MAX_SIZE`, `MERLIN_BATCH_BREAK_EVERY`,
`MERLIN_BATCH_BREAK_MIN_SECS`, `MERLIN_BATCH_BREAK_MAX_SECS`,
`MERLIN_BATCH_MAX_FAILURES`, `MERLIN_BATCH_WARMUP`.

## Webhook signatures

If a signing key exists, every delivery carries `X-Merlin-Timestamp` (unix
seconds) and `X-Merlin-Signature: sha256=<hex>`, the HMAC-SHA256 of
`"{timestamp}.{raw body}"`. Key: the instance's (`webhook: {url, secret}`, or
generated and returned once as `webhookSecret` on create) or the global
`MERLIN_WEBHOOK_SECRET`. Verify against the raw bytes, compare in constant
time and reject old timestamps. Without any key, deliveries are unsigned.

## Rate limits

Token bucket per API key (the global key, and each instance token):
`MERLIN_RATE_LIMIT_PER_MIN` (600, `0` = off) and `MERLIN_RATE_BURST` (100).
Over the limit: `429` + `Retry-After`. Failed authentications are limited per
client address (`MERLIN_AUTH_FAIL_PER_MIN`, 20, burst 10); a locked-out
address gets `429` even with the right key.

Behind a reverse proxy, list it in `MERLIN_TRUSTED_PROXIES` (addresses or CIDR,
comma-separated, e.g. `127.0.0.1,10.0.0.0/8`). `X-Forwarded-For` is then read
right to left, skipping trusted hops; it is ignored for any other peer, so it
cannot be forged. Without it, every client shares the proxy's address.

## Media

`media` is an `http(s)` URL, a `data:` URI or plain base64. URLs are fetched by
the server with SSRF guards: only public addresses (the connection is pinned to
the checked address, redirects re-checked), no more than 3 redirects, 60s
timeout. Max size `MERLIN_MEDIA_MAX_MB` (64). `MERLIN_MEDIA_ALLOW_PRIVATE=1`
allows private/local URLs. The log keeps the URL without its query string, and
never the base64.
