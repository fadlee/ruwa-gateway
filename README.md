# ruwa-gateway

A self-hosted WhatsApp HTTP API written in Rust on top of
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust). One binary, two API dialects:

- **`ruwa-gateway gowa`** is a drop-in replacement for
  [GOWA](https://github.com/aldinokemal/go-whatsapp-web-multidevice) (`go-whatsapp-web-multidevice`).
  It uses the same paths, request bodies, response envelope, error codes, webhook payloads and env names,
  so existing GOWA clients (gowa-ui, the n8n GOWA node, custom webhook consumers) keep working.
- **`ruwa-gateway waha`** speaks the [WAHA](https://github.com/devlikeapro/waha) API: `X-Api-Key` auth,
  `/api/sessions/*`, `/api/{session}/*`, and WAHA webhook events. Events are mapped after the GOWS engine.

The older name `rest` still works as an alias for `gowa`.

Only one mode runs per process. Both modes share the same storage, so you can switch modes without
scanning the QR code again (a GOWA `device_id` is a WAHA `session`).

> **Status**: GOWA `v10.8.0` contract implemented except the parts listed under
> [Not supported](#not-supported-yet), including native voice calls and Blast. WAHA mode
> (contract `2026.11.1`) is covered except the out-of-scope parts listed there. Most endpoints have been
> tested against real accounts. See [docs/HANDOFF.md](docs/HANDOFF.md) for the detailed status.

## Comparison

ruwa-gateway compared with the two projects whose APIs it implements (GOWA `v10.8.0`, WAHA `2026.11.1`).

| | **ruwa-gateway** | **GOWA** | **WAHA** |
|---|---|---|---|
| Language / runtime | Rust (single native binary) | Go (single native binary) | TypeScript / Node.js |
| WhatsApp protocol library | whatsapp-rust | whatsmeow | WEBJS (browser), NOWEB, GOWS (whatsmeow) |
| Needs a headless browser | No | No | Only with WEBJS |
| API dialect | GOWA **and** WAHA (pick per process) | GOWA | WAHA |
| Multiple WhatsApp accounts per process | Yes (devices / sessions) | Yes (devices) | Edition dependent |
| Storage | SQLite (embedded) | SQLite or PostgreSQL | Engine dependent (files, SQLite, PostgreSQL, MongoDB) |
| Webhooks | GOWA format (HMAC `X-Hub-Signature-256`) or WAHA format (HMAC SHA-512), with retries | GOWA format | WAHA format |
| Web dashboard | gowa-ui (downloaded at startup) in GOWA mode | gowa-ui | WAHA dashboard |
| Voice calls | Native (pure Rust, no external binary) | Yes (`v10.2.0`) | No |
| Bulk sends from a CSV (Blast) | Yes, in GOWA mode | Yes (`v10.8.0`) | No |
| Proxy per account | HTTP / SOCKS5 | Yes | Yes |
| Chatwoot integration | No | Yes | Yes (apps) |
| MCP server | No | Yes | Yes |
| Passkey login | No | Yes | No |
| PostgreSQL backend | No | Yes | Yes |
| License | MIT | MIT | Apache-2.0 (Core), commercial (Plus) |

Choose ruwa-gateway if you want GOWA or WAHA client compatibility in a small, self-contained binary with no
Go, Node or browser runtime. Choose upstream GOWA or WAHA if you need Chatwoot, MCP, PostgreSQL or another
feature from the "No" rows above.

## Quick start

### Binary

Download the archive for your platform from the
[releases page](https://github.com/fadlee/ruwa-gateway/releases), then:

```sh
# GOWA-compatible API on :3000 (loopback needs no auth)
APP_HOST=127.0.0.1 ./ruwa-gateway gowa

# WAHA-compatible API on :3000
WAHA_API_KEY=change-me ./ruwa-gateway waha

curl localhost:3000/health
```

Open `http://localhost:3000/` in GOWA mode to use the gowa-ui dashboard and scan the QR code.

### Docker

```sh
docker run -d --name ruwa -p 3000:3000 -v ruwa-data:/data \
  -e APP_BASIC_AUTH=admin:change-me \
  ghcr.io/fadlee/ruwa-gateway:latest          # GOWA mode (default command: gowa)

docker run -d --name ruwa-waha -p 3000:3000 -v ruwa-data:/data \
  -e WAHA_API_KEY=change-me \
  ghcr.io/fadlee/ruwa-gateway:latest waha     # WAHA mode
```

- `/data` holds the sessions (`storages/`) and media (`statics/`). Use a named volume so that the
  ownership (uid 10001) is correct.
- The image includes ffmpeg (video, voice notes, stickers). The health check uses `GET /health`.
- To build the image yourself: `docker build -t ruwa-gateway .`

### From source

```sh
cargo build --release --features bundled   # embeds SQLite
APP_HOST=127.0.0.1 cargo run -- gowa       # development server
```

Without the `bundled` feature the binary links against the system `libsqlite3`. ffmpeg must be on `PATH`
for video, voice note and sticker conversion.

## Configuration

Each mode reads the env names of the project it imitates, so an existing `.env` or docker-compose file can be
reused. Every env var also has a matching CLI flag (`ruwa-gateway gowa --help`).

**GOWA mode** (full list: [docs/SPEC.md](docs/SPEC.md) §7, upstream reference:
[docs/upstream/gowa.env.example](docs/upstream/gowa.env.example)):

| Variable | Purpose |
|---|---|
| `APP_PORT`, `APP_HOST`, `APP_BASE_PATH` | Listen address and path prefix |
| `APP_BASIC_AUTH` | `user:pass` pairs, comma-separated |
| `APP_ALLOW_UNAUTHENTICATED` | Allow a non-loopback bind without basic auth (only behind an authenticating proxy) |
| `APP_CORS_ALLOWED_ORIGINS` | Allowed CORS origins; empty allows any origin |
| `APP_TRUSTED_ORIGINS` | Extra browser origins allowed to make state-changing requests (see [Security](#security)) |
| `APP_TRUSTED_PROXIES` | Reverse proxies whose `X-Forwarded-*` headers are honoured |
| `APP_STATICS_REQUIRE_AUTH` | Require basic auth for QR codes and media under `/statics` |
| `WHATSAPP_SEND_PACING_ENABLED`, `WHATSAPP_SEND_PACING_DAILY_LIMITS`, `WHATSAPP_SEND_PACING_NEW_CHAT_LIMITS` | Opt-in daily limits on sends and new conversations per account (`429` with `Retry-After` when used up) |
| `WHATSAPP_WEBHOOK`, `WHATSAPP_WEBHOOK_SECRET`, `WHATSAPP_WEBHOOK_EVENTS` | Webhook targets, HMAC secret, event filter |
| `WHATSAPP_PROXY` | Proxy for WhatsApp connections (`http://` or `socks5://`) |
| `WHATSAPP_VOIP_ENABLED` | Enable the voice call endpoints |
| `WHATSAPP_FULL_HISTORY_SYNC`, `_DAYS`, `_SIZE_MB` | Ask the phone for the full message history when a device pairs (new pairings only) |

**WAHA mode** (upstream reference: [docs/upstream/waha/waha.env.example](docs/upstream/waha/waha.env.example)):
`WAHA_API_KEY` (or `WHATSAPP_API_KEY`), `WHATSAPP_API_PORT`, `WHATSAPP_HOOK_URL`, `WHATSAPP_HOOK_EVENTS`,
`WHATSAPP_HOOK_HMAC_KEY`, `WHATSAPP_PROXY_SERVER*`, `WHATSAPP_START_SESSION`, `WHATSAPP_RESTART_ALL_SESSIONS`,
`WHATSAPP_FILES_FOLDER`, `WHATSAPP_FILES_LIFETIME`, `WAHA_SESSION_CONFIG_IGNORE_*`.

## Security

- GOWA mode refuses to start on a non-loopback address without `APP_BASIC_AUTH`, unless
  `APP_ALLOW_UNAUTHENTICATED=true`. WAHA mode, like WAHA, generates a random API key when none (or a
  well-known default) is set, unless `WAHA_NO_API_KEY=true`.
- **Browser origin guard (GOWA mode)**: state-changing requests (`POST`, `PUT`, `PATCH`, `DELETE`, plus the
  mutating `GET /devices/{id}/login` and `GET /group/invite-link?reset=true`) that carry an `Origin` or
  `Referer` header must come from the server's own host, an `APP_TRUSTED_ORIGINS` entry or a specific
  `APP_CORS_ALLOWED_ORIGINS` entry. Otherwise they get `403 CROSS_SITE_REQUEST_BLOCKED`. A CORS wildcard
  does not trust any origin. Clients that send neither header (curl, n8n, server integrations) are not
  affected. The `/ws` and `/call/audio` WebSockets apply the same rule. If you host a dashboard on another
  origin, add it, for example `APP_TRUSTED_ORIGINS=https://ui.example.com`.
- Webhooks are signed (HMAC) in both modes.

## Not supported (yet)

- Chatwoot, MCP server and MCP OAuth, passkey login, PostgreSQL backend.
- GOWA: video calls (`/call/video`), S3 media storage (`MEDIA_STORAGE`), and the separate key and chat databases
  (`DB_KEYS_URI`, `CHAT_STORAGE_URI`).
- WAHA: Apps, API key management, MCP, screenshots, debug endpoints, buttons/lists.

See [docs/PLAN.md](docs/PLAN.md) for the roadmap.

## Monitoring

`GET /health` (plain `OK`), `GET /app/metrics` (JSON) and `GET /metrics` (Prometheus) in GOWA mode;
`GET /health`, `GET /api/server/status` and `GET /api/server/version` in WAHA mode.

## Releases

Archives follow GOWA's naming (`ruwa-gateway_<version>_<os>_<arch>.zip` plus `checksums.txt`):

- `linux`: `amd64`, `arm64`, `armv7`, `386` (static musl, SQLite embedded)
- `darwin`: `amd64`, `arm64`
- `windows`: `amd64`, `386`
- `android`: `arm64` (command-line binary, plus a signed APK of the wrapper app; see [android/README.md](android/README.md))

A multi-arch Docker image (`linux/amd64`, `linux/arm64`, `linux/arm/v7`) is published to GHCR.
`.github/workflows/release.yml` runs when a `vX.Y.Z` tag is pushed. The tag must match `version` in
`Cargo.toml`.

### Upgrading

Back up the storage directory (`storages/`, or the `/data` volume in Docker) before you upgrade. The databases are
migrated on the first start, and an older version may not work with a migrated database.

## Documentation

Project docs are written in Indonesian.

- [docs/SPEC.md](docs/SPEC.md): specification and compatibility contract
- [docs/PLAN.md](docs/PLAN.md): phase plan
- [docs/HANDOFF.md](docs/HANDOFF.md): current status, decisions and known gotchas
- [docs/error-codes.md](docs/error-codes.md): error codes
- [docs/upstream/](docs/upstream/): GOWA and WAHA contract snapshots used by the tests

## Disclaimer

This is an unofficial client and is not affiliated with WhatsApp or Meta. Using it may violate the WhatsApp
Terms of Service and can get your account banned.
