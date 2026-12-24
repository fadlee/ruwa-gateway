# ruwa-gateway — Spesifikasi

> REST API WhatsApp yang kompatibel dengan **GOWA** (`aldinokemal/go-whatsapp-web-multidevice`),
> ditulis dalam Rust di atas **whatsapp-rust** (`oxidezap/whatsapp-rust`).

Status: mengikuti GOWA `v10.8.0` — diperbarui 2026-12-25

## 1. Tujuan

1. **Drop-in replacement GOWA** untuk client yang ada (n8n node `@aldinokemal2104/n8n-nodes-gowa`,
   gowa-ui, integrasi custom berbasis webhook): path, method, request body, response envelope,
   header, dan payload webhook harus identik.
2. Footprint kecil: satu binary statis, memori idle rendah, multi-device dalam satu proses.
3. Konfigurasi memakai nama flag/env yang sama dengan GOWA (`APP_PORT`, `APP_BASIC_AUTH`,
   `WHATSAPP_WEBHOOK`, dst.) supaya file `.env` / docker-compose lama bisa dipakai ulang.

### Non-goal (setidaknya sampai v1)

- Integrasi Chatwoot (`/chatwoot/*`, `CHATWOOT_*`).
- MCP server (`/mcp`) dan MCP OAuth.
- Migrasi otomatis sesi dari database whatsmeow (lihat §9 — dieksplorasi terpisah).
- Panggilan video (`/call/video`; butuh worker bertanda tangan GOWA). Panggilan suara sudah ada.
- Media S3 (`MEDIA_STORAGE`, `S3_*`) dan database terpisah (`DB_KEYS_URI`, `CHAT_STORAGE_URI`).

## 2. Referensi kontrak

Sumber kebenaran kompatibilitas (GOWA `v10.8.0`, commit di `docs/upstream/README.md`):

| Dokumen | Isi |
|---|---|
| `docs/openapi.yaml` (GOWA) | 130 path REST (144 operasi), schema request/response |
| `docs/webhook-payload.md` (GOWA) | 27 event webhook, format payload, HMAC |
| `src/.env.example` (GOWA) | nama konfigurasi |

Salinan snapshot disimpan di `docs/upstream/` (lihat PLAN fase 0) dan dipakai sebagai fixture contract test.

## 3. Arsitektur

```
┌──────────────────────────── ruwa-gateway (1 proses) ────────────────────────────┐
│ HTTP (axum)                                                                     │
│   middleware: base-path → basic-auth → CORS → device-scope (X-Device-Id)        │
│   handlers: app / devices / send / message / user / chat / group / newsletter   │
│        │                                                                        │
│ Usecase layer (logika GOWA: validasi, normalisasi JID, mention, media prep)     │
│        │                                                                        │
│ DeviceManager ── Arc<DeviceInstance> per slot                                   │
│        │            ├─ whatsapp_rust::Bot / Client  (protokol, E2E)             │
│        │            ├─ SqliteStore  storages/devices/<id>/session.db            │
│        │            └─ event pump → EventMapper → Webhook dispatcher / WS hub    │
│        │                                                                        │
│ Registry DB (storages/ruwa.db): device slots, webhook per-device, chat storage, │
│   scheduled sends                                                               │
└─────────────────────────────────────────────────────────────────────────────────┘
```

### 3.1 Crate / modul

Satu binary crate `ruwa-gateway` dengan modul:

| Modul | Tanggung jawab |
|---|---|
| `config` | CLI (clap) + env, nama mengikuti GOWA |
| `http` | router axum, middleware (auth, device scope, CORS), response envelope |
| `http::routes::*` | satu file per grup endpoint GOWA (handler tipis) |
| `usecase` | logika GOWA `usecase/`: validasi, resolusi JID, builder pesan |
| `error` | `ApiError` dengan kode/pesan GOWA (lihat `docs/error-codes.md`) |
| `device` | `DeviceManager`, `DeviceInstance`, lifecycle (login, logout, reconnect), event pump |
| `wa` | adapter tipis ke whatsapp-rust (konversi JID, builder pesan, upload media) |
| `events` | mapping `whatsapp_rust::Event` → event GOWA |
| `webhook` | dispatcher, filter, HMAC, retry |
| `storage` | registry + chat storage (SQLite via `diesel`) |
| `media` | sticker WebP, kompresi gambar/video (ffmpeg opsional) |

### 3.2 Dependensi utama

- `whatsapp-rust` — **di-pin ke git rev** (versi crates.io 0.7.0 mengaktifkan `simd` yang butuh
  nightly). Fitur: `sqlite-storage, tokio-transport, tokio-runtime, ureq-client, tokio-native, ring, voip-mlow, voip-relay-native`.
- `tokio`, `axum`, `tower-http` (CORS, trace), `serde`/`serde_json`, `clap` (derive + env),
- `diesel` 2.4 (sqlite) untuk registry & chat storage — **bukan sqlx**: whatsapp-rust sudah membawa diesel + `libsqlite3-sys` 0.40, dan dua versi `libsqlite3-sys` akan bentrok (`links = "sqlite3"`), `reqwest` (rustls) untuk webhook,
- `hmac` + `sha2` untuk signature, `qrcode` + `image` untuk PNG QR, `tracing`.
- Media: `image` (thumbnail/kompresi), `infer` + `mime_guess` (MIME), `serde_html_form` (form/multipart),
  ffmpeg/ffprobe eksternal (opsional; wajib untuk video dan konversi PTT, sama seperti GOWA).
- URL dari user (`*_url`, link preview) diambil lewat `media::fetch` yang menolak alamat non-publik
  (loopback, privat, link-local, CGNAT) di setiap hop redirect.

Toolchain: Rust stable ≥ 1.95 (MSRV whatsapp-rust).

## 4. Kontrak HTTP

### 4.1 Envelope response

Semua response JSON:

```json
{ "code": "SUCCESS", "message": "Success", "results": { ... } }
```

- `results` di-omit bila kosong (`omitempty`).
- Error validasi: HTTP 400, `code: "VALIDATION_ERROR"`, pesan gaya ozzo (`phone: cannot be blank.`).
- Error lain / gagal bind body: HTTP 500, `code: "INTERNAL_SERVER_ERROR"`.
- Daftar lengkap kode: [error-codes.md](error-codes.md).
- **Bukan JSON**: basic auth gagal → 401 teks `Unauthorized` + `WWW-Authenticate`;
  `GET /health` → teks `OK`.

### 4.2 Autentikasi

- `APP_BASIC_AUTH=user1:pass1,user2:pass2` → HTTP Basic.
- Kosong + bind non-loopback → **refuse to start** kecuali `APP_ALLOW_UNAUTHENTICATED=true`.
- WebSocket (`/ws`): `?authorization=<base64(user:pass)>` diterima sebagai alternatif header.
- Tanpa auth: `/health` (selalu di root, mengabaikan base path) dan `{base}/statics/*`
  (QR & media; GOWA mendaftarkannya sebelum middleware auth), kecuali `APP_STATICS_REQUIRE_AUTH=true`.
- `/app/info` butuh auth tapi tidak butuh device; route lain butuh auth + device scope
  atau `{device_id}` di path (`/devices/{device_id}/*`).

### 4.3 Device scoping

- Endpoint device-scoped membaca `X-Device-Id` header, lalu fallback query `device_id`.
- Jika tidak ada dan hanya satu device terdaftar → pakai device itu.
- Jika tidak ada dan >1 device → 400 `device_id is required via X-Device-Id header or device_id query`.
- Device tidak dikenal → 404 `device not found; create a device first from /api/devices or provide a valid X-Device-Id`.
- `X-Device-Id` juga boleh berisi JID akun; header di-URL-decode.
- Bila belum ada slot sama sekali, slot `default` dibuat otomatis (pengganti instance transient GOWA).

### 4.4 Cakupan endpoint per milestone

| Grup | Endpoint | Milestone |
|---|---|---|
| health/app | `/health`, `/app/info`, `/metrics` (Prometheus); `/app/login` dan `/app/*` per device lain sudah dihapus sejak GOWA v10 | M1 / GOWA v10 |
| devices | `/devices`, `/devices/{id}`, `/devices/{id}/login`, `/login/code`, `/logout`, `/reconnect`, `/status`, `/webhook`, `/proxy`, `/proxy/check` | M2 / GOWA v10 (proxy) |
| send (dasar) | `/send/message`, `/send/image`, `/send/file`, `/send/audio`, `/send/video`, `/send/location`, `/send/contact`, `/send/link` | M1 (message) / M2 (media) |
| send (lanjut) | `/send/sticker`, `/send/poll`, `/send/presence`, `/send/chat-presence` | M3 |
| user | `/user/block`, `/user/unblock`, `/user/check`, `/user/info`, `/user/avatar` (GET/POST/DELETE), `/user/about`, `/user/pushname`, `/user/my/*`, `/user/business-profile`, `/user/presence/subscribe` | M2 (`check`,`info`) / M3 / GOWA v10.8.0 (`about`, hapus avatar) |
| message | `/message/{id}/revoke|delete|reaction|update|read|played|star|unstar|pin|unpin|forward|download|poll-vote` | M3 / GOWA v10 |
| chat | `/chats` (`label_id`, `include_labels`), `/chat/{jid}/messages` (`include_labels`), `/history`, `/pin`, `/disappearing`, `/archive`, `/read`, `/mute`, `/delete`, `/label` | M3 / GOWA v10.8.0 (`mute`, `delete`, label) |
| labels | `GET|POST /labels`, `PATCH|DELETE /labels/{label_id}` | GOWA v10.6.0 |
| group | semua `/group/*` | M3 |
| newsletter | semua `/newsletter/*` (`create`, `mute`, `unmute`, `directory`, `message-updates` sejak GOWA v10.6–v10.8) | M4 / GOWA v10.8.0 |
| schedule | `/send/schedules*` + field `scheduled_at` di send | M4 |
| blast | `/send/blasts*` (CSV penerima + template, satu penerima per interval per akun) | GOWA v10.8.0 |
| call | `/call/reject`, `/call/logs`, `/call/start|answer|hangup|media|status|recording`, `/call/audio` (WebSocket) | M3 / GOWA v10.2.0 |
| ws/ui | `/ws`, serve gowa-ui di `/` | M4 |
| app metrics | `/app/metrics` | M4 (selesai) |
| passkey | `/devices/{device_id}/passkey*` | M5 (opsional, belum ada) |
| interactive | `/send/interactive` | GOWA v10.8.0 (eksperimental) |
| chatwoot, mcp | — | di luar scope v1 |

### 4.5 Login QR

`GET /devices/{device_id}/login` → `results: { device_id, qr_link, qr_duration }`. `qr_link` adalah URL PNG yang
disajikan server di `/statics/qrcode/scan-qr-<id>.png` (sama dengan GOWA), dibangkitkan dari
event `PairingQrCode`.

`POST /devices/{device_id}/login/code` dengan body `{"phone": "..."}` → `results: { device_id, pair_code }` dari event `PairingCode`.

### 4.6 Format JID input

Field `phone` menerima: nomor polos (`628xxx`), JID user (`628xxx@s.whatsapp.net`), JID grup
(`...@g.us`), newsletter (`...@newsletter`), `status@broadcast`. Normalisasi mengikuti
`pkg/utils` GOWA (strip `+`, spasi, `-`; tambahkan suffix `@s.whatsapp.net` bila polos).
Sejak GOWA `v10.6.0` tidak ada lagi `WHATSAPP_ACCOUNT_VALIDATION`: jalur kirim (`/send/*` kecuali
presence, forward, mention) selalu mencari nomor lewat `is_on_whatsapp` kecuali LID nomor itu sudah
diketahui, lalu memakai ejaan nomor yang terdaftar (GOWA `registeredRecipient`); nomor tak terdaftar →
`400 INVALID_JID` `recipient is not on WhatsApp: <nomor>`. Endpoint lain (chat, grup, user, message)
tidak mencari nomor. `POST /send/chat-presence` memakai LID kontak bila diketahui (GOWA `v10.7.0`).

## 5. Webhook

### 5.1 Envelope

```json
{
  "event": "message",
  "device_id": "org_2",
  "device_jid": "628123456789@s.whatsapp.net",
  "timestamp": "2026-10-28T09:00:00Z",
  "payload": { }
}
```

- `device_id` = ID slot (nilai yang sama dengan `X-Device-Id`); `device_jid` = JID akun. `session_id` dihapus sejak GOWA v10.
- Header `X-Hub-Signature-256: sha256=<hex HMAC-SHA256(body, secret)>`.
- Konfigurasi global: `WHATSAPP_WEBHOOK` (multi URL dipisah koma), `WHATSAPP_WEBHOOK_SECRET`,
  `WHATSAPP_WEBHOOK_EVENTS`, `WHATSAPP_WEBHOOK_IGNORE_JIDS`, `WHATSAPP_WEBHOOK_INSECURE_SKIP_VERIFY`.
- Per-device override via `POST /devices` / `/devices/{id}/webhook`.
- Delivery: async per URL, `WHATSAPP_WEBHOOK_MAX_ATTEMPTS` (default 5) dengan timeout
  `WHATSAPP_WEBHOOK_TIMEOUT` (default 10 detik) per percobaan. Jeda retry = equal jitter GOWA `v10.4.0`:
  batas atas 1 s berlipat dua sampai 60 s, jeda acak antara setengah batas dan batas (0,5–1, 1–2, 2–4,
  4–8 s, …). Batas waktu total per URL = jumlah timeout + jumlah batas jeda (65 s dengan default).
  `WHATSAPP_WEBHOOK_RETRY_DELAY` dihapus: env diabaikan, flag `--webhook-retry-delay` ditolak saat start.

### 5.2 Mapping event

| Event GOWA | Sumber `whatsapp_rust::Event` | Milestone |
|---|---|---|
| `message` | `Messages` (non-reaction/edit/revoke); objek `poll` untuk poll dibuat/vote/edit/tambah opsi (v10.5.0) | M1 |
| `message.ack` | `Receipt` | M1 |
| `message.reaction` | `Messages` dengan `reactionMessage` | M2 |
| `message.revoked` | `Messages` dengan `protocolMessage.REVOKE` | M2 |
| `message.edited` | `Messages` dengan `protocolMessage.MESSAGE_EDIT` | M2 |
| `message.deleted` | `DeleteMessageForMeUpdate` | M3 |
| `chat_presence` | `ChatPresence` | M2 |
| `presence` | `Presence` | M3 |
| `group.participants`, `group.info`, `group.joined` | `GroupUpdate`; `group.info` satu event per notifikasi dengan `changes` | M3 / GOWA v10.8.0 |
| `label.edit`, `label.association` | `LabelEditUpdate`, `LabelAssociationUpdate` | M3 |
| `newsletter.message`, `newsletter.joined|left|mute` | `NewsletterLiveUpdate`, `MexNotification` | M4 / GOWA v10.8.0 |
| `call.offer` | `IncomingCall` (+ `WHATSAPP_AUTO_REJECT_CALL`) | M3 |
| `call.accept`, `call.reject`, `call.terminate` | notifikasi panggilan | GOWA v10 |
| `device.paired`, `device.connected`, `device.disconnected` | siklus koneksi; `device.disconnected` membawa `reason` | GOWA v10 / v10.8.0 |
| `device.logged_out` | `LoggedOut` | M1 |
| `device.temporary_ban` | `TemporaryBan` | M2 |
| `device.reachout_timelock` | `ReachoutTimelockUpdate` | M3 |

Field payload (`id`, `chat_id`, `from`, `from_lid`, `sender_display_name`, `from_name`,
`timestamp` RFC3339, `is_from_me`, `body`, media fields, `quoted_*`, `mentions`, …) mengikuti
contoh JSON di `webhook-payload.md` persis. Setiap contoh di dokumen itu menjadi golden test.

## 6. Penyimpanan

| File | Isi | Owner |
|---|---|---|
| `storages/devices/<storage_key>/session.db` (`storage_key` = id bila aman sebagai nama file, selain itu `x`+hex) | state protokol (keys, sessions, app state) | whatsapp-rust `SqliteStore` |
| `storages/ruwa.db` | `devices` (slot, `storage_key`, jid, webhook cfg, proxy, `is_business`), `chats`, `messages`, `message_reactions`, `message_edits`, `poll_definitions`, `scheduled_sends`, `blasts`, `blast_recipients`, `blast_cooldowns` | ruwa-gateway (diesel migrations) |
| `statics/media/` | media terunduh (`WHATSAPP_AUTO_DOWNLOAD_MEDIA`), disajikan publik di `/statics/media` seperti GOWA | ruwa-gateway |
| `statics/qrcode/` | PNG QR | ruwa-gateway |

Skema chat storage meniru tabel GOWA `infrastructure/chatstorage/sqlite_repository.go` agar query
`/chats` dan `/chat/{jid}/messages` menghasilkan bentuk response yang sama.

Postgres: tidak di v1. Bila dibutuhkan, implementasi trait `wacore::store::traits::Backend`
sendiri + diesel postgres untuk registry.

## 7. Konfigurasi

Aturan flag (mengikuti cobra GOWA): flag pendek `-p` (`--port`), `-H` (`--host`), `-d` (`--debug`), `-b` (`--basic-auth`), `-w` (`--webhook`). Semua flag boolean menerima `--flag` (= `true`), `--flag=true|false`, dan `--flag true|false` (bentuk terakhir tambahan dari kami, tetap diterima agar skrip v0.2.0 tidak rusak). Teruji di `config.rs`.

| Flag | Env | Default |
|---|---|---|
| `--port` | `APP_PORT` | `3000` |
| `--host` | `APP_HOST` | `0.0.0.0` |
| `--debug` | `APP_DEBUG` | `false` |
| `--os` | `APP_OS` | `Chrome` |
| `--basic-auth` | `APP_BASIC_AUTH` | — |
| `--allow-unauthenticated` | `APP_ALLOW_UNAUTHENTICATED` | `false` |
| `--statics-require-auth` | `APP_STATICS_REQUIRE_AUTH` | `false` (`true` = QR dan media di `/statics` butuh basic auth) |
| `--base-path` | `APP_BASE_PATH` | — |
| `--cors-allowed-origins` | `APP_CORS_ALLOWED_ORIGINS` | — |
| `--trusted-origins` | `APP_TRUSTED_ORIGINS` | — (origin browser tambahan, dipisah koma, yang boleh melakukan request pengubah state; selain host request sendiri dan entri spesifik `APP_CORS_ALLOWED_ORIGINS`; wildcard CORS tidak dipercaya. Pelanggaran → 403 `CROSS_SITE_REQUEST_BLOCKED`, lihat `src/http/origin.rs`) |
| `--trusted-proxies` | `APP_TRUSTED_PROXIES` | — (IP/CIDR dipisah koma, mis. `0.0.0.0/0` atau `10.0.0.0/8`; hanya peer dari daftar ini yang `X-Forwarded-Proto`/`-Host`-nya dipakai untuk `qr_link`/`file_url`; kosong = tak ada yang dipercaya; entri salah → gagal start) |
| `--timezone` | `APP_TIMEZONE` | `UTC` (zona IANA untuk timestamp respons REST chat/pesan/newsletter; webhook & storage tetap UTC; nama tak dikenal → gagal start) |
| `--ui-enabled`, `--ui-auto-update` | `APP_UI_ENABLED`, `APP_UI_AUTO_UPDATE` | `true` |
| `--ui-repo`, `--ui-asset-name` | `APP_UI_REPO`, `APP_UI_ASSET_NAME` | `aldinokemal/gowa-ui`, `gowa-ui.html` |
| `--ui-update-interval` | `APP_UI_UPDATE_INTERVAL` | `3h` |
| `--ui-github-token`, `--ui-asset-sha256` | `APP_UI_GITHUB_TOKEN`, `APP_UI_ASSET_SHA256` | — |
| `--webhook` | `WHATSAPP_WEBHOOK` | — |
| `--webhook-secret` | `WHATSAPP_WEBHOOK_SECRET` | `secret` |
| `--webhook-events` | `WHATSAPP_WEBHOOK_EVENTS` | semua |
| `--webhook-headers` | `WHATSAPP_WEBHOOK_HEADERS` | — (`Name: Value` dipisah koma, hanya untuk URL webhook global) |
| `--webhook-max-attempts` | `WHATSAPP_WEBHOOK_MAX_ATTEMPTS` | `5` (1–20, per URL) |
| `--webhook-timeout` | `WHATSAPP_WEBHOOK_TIMEOUT` | `10s` (per percobaan) |
| `--webhook-ignore-jids` | `WHATSAPP_WEBHOOK_IGNORE_JIDS` | — |
| `--webhook-insecure-skip-verify` | `WHATSAPP_WEBHOOK_INSECURE_SKIP_VERIFY` | `false` |
| `--webhook-device-merge-global` | `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL` | `false` (`true` = device yang punya webhook sendiri tetap mengirim ke URL global, dengan secret & filter event global; URL yang sama tak dikirim dua kali) |
| `--webhook-all-device-receipts` | `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS` | `false` (`true` = receipt `delivery` dari device tertaut kontak ikut diteruskan) |
| `--webhook-include-outgoing` | `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING` | `false` (`true` = webhook `message` juga untuk pesan yang dikirim lewat API; di GOWA env ini hanya ada di `.env.example`, tidak dibaca kode) |
| `--webhook-include-raw` | `WHATSAPP_WEBHOOK_INCLUDE_RAW` | `false` (`true` = `payload.raw` di `message`, `message.reaction|revoked|edited`: `info` bentuk `types.MessageInfo` whatsmeow, `message` protojson tanpa wrapper; bisa memuat media key/URL/message secret) |
| `--whatsapp-proxy` | `WHATSAPP_PROXY` | — (`socks5://`/`socks5h://`/`http://`/`https://`, boleh `user:pass@`; untuk WebSocket + upload/unduh media; URL dari user tetap langsung; URL tak valid → gagal start) |
| `--presence-on-connect` | `WHATSAPP_PRESENCE_ON_CONNECT` | `unavailable` |
| `--full-history-sync` | `WHATSAPP_FULL_HISTORY_SYNC` | `false` (`true` = pairing **baru** sebagai `DESKTOP` dan minta riwayat penuh dari HP; potongan riwayat `FULL` ikut disimpan ke chat storage, beda dari GOWA yang membuangnya) |
| `--full-history-days` | `WHATSAPP_FULL_HISTORY_DAYS` | `3650` (`FullSyncDaysLimit`; < 1 atau bukan angka → gagal start) |
| `--full-history-size-mb` | `WHATSAPP_FULL_HISTORY_SIZE_MB` | `10240` (`FullSyncSizeMbLimit`; < 1 atau bukan angka → gagal start) |
| `--presence-pulse-enabled` | `WHATSAPP_PRESENCE_PULSE_ENABLED` | `true` |
| `--presence-pulse-interval`, `--presence-pulse-duration` | `WHATSAPP_PRESENCE_PULSE_INTERVAL`, `WHATSAPP_PRESENCE_PULSE_DURATION` | `24h`, `5m` |
| `--send-pacing-enabled` | `WHATSAPP_SEND_PACING_ENABLED` | `false` (`true` = batasi kiriman per akun; butuh batas harian) |
| `--send-pacing-daily-limits` | `WHATSAPP_SEND_PACING_DAILY_LIMITS` | — (mis. `20,40,80,160`: batas kiriman per hari UTC sejak pairing, entri terakhir berulang; salah tulis → gagal start walau pacing mati) |
| `--send-pacing-new-chat-limits` | `WHATSAPP_SEND_PACING_NEW_CHAT_LIMITS` | — (format sama, percakapan pribadi baru per hari UTC, balasan tidak dihitung; kosong/`0` = tanpa batas) |
| `--autoreply` | `WHATSAPP_AUTO_REPLY` | — (nama flag sama dengan GOWA; `--auto-reply` dari v0.2.0 tetap diterima sebagai alias tersembunyi) |
| `--auto-mark-read` | `WHATSAPP_AUTO_MARK_READ` | `false` |
| `--auto-reject-call` | `WHATSAPP_AUTO_REJECT_CALL` | `false` |
| `--voip-enabled` | `WHATSAPP_VOIP_ENABLED` | `false` (`true` = endpoint `/call/*` untuk panggilan suara 1:1) |
| `--voip-plugin-path` | `WHATSAPP_VOIP_PLUGIN_PATH` | — (diterima agar `.env` GOWA jalan, diabaikan) |
| `--auto-download-media` | `WHATSAPP_AUTO_DOWNLOAD_MEDIA` | `true` |
| `--ignore-status-media` | `WHATSAPP_IGNORE_STATUS_MEDIA` | `false` (`true` = media status `status@broadcast` tidak diunduh; webhook memuat bentuk `{url, ...}`) |
| ~~`--account-validation`~~ | ~~`WHATSAPP_ACCOUNT_VALIDATION`~~ | dihapus (GOWA `v10.6.0`): env diabaikan, flag ditolak saat start |
| `--db-uri` | `DB_URI` | `file:storages/ruwa.db` (hanya sqlite di v1) |

CLI subcommand: `ruwa-gateway gowa` (mode GOWA; `rest`, nama sebelum v0.2 yang sama dengan GOWA v6+, tetap diterima sebagai alias tersembunyi), `ruwa-gateway waha`, `ruwa-gateway version`.

## 8. Strategi verifikasi kompatibilitas

1. **Contract test OpenAPI**: setiap route yang diimplementasikan divalidasi terhadap
   `docs/upstream/openapi.yaml` (request & response schema).
2. **Golden webhook test**: setiap contoh JSON di `webhook-payload.md` direproduksi dari
   fixture event whatsapp-rust → serialize → bandingkan (field-by-field, abaikan urutan).
3. **Differential test (manual)**: GOWA dan ruwa-gateway dijalankan berdampingan dengan dua akun
   test; request yang sama dikirim ke keduanya, response dan webhook dibandingkan.
4. Smoke test n8n node GOWA terhadap ruwa-gateway.

## 9. Risiko & keputusan terbuka

| # | Risiko | Mitigasi |
|---|---|---|
| R1 | Detail kontrak (nama field, kode error) melenceng | §8 contract/golden test sejak M1 |
| R2 | whatsapp-rust berubah cepat, API belum stabil | pin git rev, adapter `wa` tipis, update terjadwal |
| R3 | Migrasi sesi whatsmeow → whatsapp-rust | whatsapp-rust punya fitur `legacy-session-interop` untuk "migrating externally produced auth state" — riset terpisah (spike), default: scan ulang QR |
| R4 | Butuh Postgres | implementasi `Backend` trait sendiri, ditunda |
| R5 | Fitur media (kompresi video) butuh ffmpeg | opsional, deteksi saat runtime seperti GOWA |
| R6 | Pesan interactive/native-flow | eksperimental; sukses API tidak menjamin tampil di HP penerima |
| R7 | ToS WhatsApp / ban akun | sama dengan GOWA; dokumentasikan |
