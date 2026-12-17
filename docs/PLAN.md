# ruwa-gateway — Rencana Implementasi

Lihat [SPEC.md](SPEC.md) untuk kontrak. Dokumen ini urutan kerja dan definisi selesai per fase.

## Fase 0 — Fondasi (scaffold)

- [x] `git init`, `.gitignore`, `README.md`
- [x] Cargo project, pin `whatsapp-rust` git rev, toolchain stable
- [x] Modul kosong sesuai SPEC §3.1, `config` (clap + env), `tracing`
- [x] axum server: `/health`, envelope response `{code,message,results}`, error type
- [x] Middleware basic auth + aturan refuse-to-start
- [x] Snapshot kontrak upstream ke `docs/upstream/` (`openapi.yaml`, `webhook-payload.md`, `.env.example`) + catat commit GOWA
- [x] Ekstrak daftar kode error GOWA ke `docs/error-codes.md`

**Selesai bila**: `cargo run -- rest` (kini `gowa`) menyala, `GET /health` OK, `cargo test` & `cargo clippy` hijau.

## Fase 1 — M1: satu device, kirim teks, webhook dasar

- [x] `DeviceManager` dengan satu slot default; `SqliteStore` per slot
- [x] `/app/login` (QR PNG di `/statics/qrcode/`), `/app/login-with-code`, `/app/logout`, `/app/reconnect`, `/app/status`, `/app/devices`, `/app/info` — QR terverifikasi live; pair code belum dites dengan HP
- [x] Middleware device scope (`X-Device-Id` / `device_id` / default tunggal)
- [x] Normalisasi JID (port `pkg/utils` GOWA) + unit test
- [x] `/send/message` (teks, reply, mentions, `@everyone`, duration) — belum dites kirim ke HP sungguhan
- [x] Event pump → `message`, `message.ack`, `device.logged_out` (+ `message.reaction|revoked|edited` lebih awal dari rencana M2)
- [x] Webhook dispatcher: multi URL, HMAC, filter event, ignore JIDs, retry
- [x] Golden test untuk contoh `message` (text, reply, mentions) & `message.ack`

- [ ] **Uji manual dengan akun test** (lihat HANDOFF): scan QR, kirim teks, terima webhook

**Selesai bila**: pairing via QR berhasil dengan akun test, kirim teks dari API sampai di HP,
pesan masuk memicu webhook dengan payload identik contoh GOWA.

## Fase 2 — M2: multi-device + media

- [x] Registry `storages/ruwa.db` (diesel migrations), tabel `devices`
- [x] Semua `/devices/*` termasuk webhook per device
- [x] Restore semua device saat startup
- [x] Upload media: `/send/image|file|audio|video`, `/send/location|contact|link` (JSON, form, multipart; ffmpeg untuk video/PTT)
- [x] `/user/check`, `/user/info`
- [x] Event: `message.reaction|revoked|edited`, `chat_presence`, `device.temporary_ban`
- [x] Payload media di webhook + auto-download media ke `statics/media/` (path GOWA) + kontak/lokasi

- [ ] **Uji manual dengan akun test** (gabung dengan uji M1, lihat HANDOFF)

**Selesai bila**: dua akun aktif paralel, n8n node GOWA bisa kirim teks & gambar ke keduanya.

## Fase 3 — M3: chat storage, message ops, grup, user

- [x] Chat storage (tabel meniru GOWA), isi dari pesan live + history sync
- [x] `/chats`, `/chat/{jid}/*`
- [x] `/message/{id}/*` (revoke, delete, reaction, update, read, played, star, forward, download)
- [x] Semua `/group/*` (19 route: create/join/leave/info/participants/requests/photo/name/locked/announce/topic/invite-link/export CSV)
- [x] `/user/my/groups`
- [x] Backfill nama (pola zapfast): antrean nama grup (`device/backfill.rs`) + replay kontak sekali per link
- [x] `/user/my/privacy`, `/user/pushname`, `/user/my/contacts`, `/user/my/contacts/detailed`
- [x] `/user/presence/subscribe`, `/user/avatar` (GET + POST)
- [x] `/send/sticker`, `/send/presence`, `/send/chat-presence`
- [x] `/send/poll`
- [x] `/user/my/newsletters`, `/user/business-profile`
- [x] `/call/reject`, event `call.offer`, `WHATSAPP_AUTO_REJECT_CALL`
- [x] Event `message.deleted`
- [x] Event `presence`, presence on connect + pulse (`WHATSAPP_PRESENCE_*`)
- [x] `WHATSAPP_AUTO_REPLY`, `WHATSAPP_AUTO_MARK_READ`
- [x] Event `group.participants|info|joined` (dari `GroupUpdate`)
- [x] Event `label.edit`, `label.association`
- [x] Event `device.reachout_timelock` + error 463 → `WA_REACHOUT_TIMELOCK` (via `Event::ServerAck`)

## Fase 4 — M4: newsletter, scheduler, UI

- [x] `/newsletter/follow|unfollow|info|messages|messages/{id}/download`
- [x] `/newsletter/live-updates` (GET/POST/DELETE, renew otomatis) + event `newsletter.message`
- [ ] `/newsletter/message-updates|directory` + event `newsletter.joined|left|mute` (SDK tak mengeluarkan event-nya)
- [x] Scheduler persisten (`scheduled_sends`), `/send/schedules*`, retry dengan message id sama (semua `/send/*` kecuali presence, plus `/message/{id}/forward`)
- [x] serve gowa-ui (download release + verifikasi SHA-256) — dikerjakan lebih awal untuk uji manual
- [x] `/ws` hub
- [x] update UI berkala (retry + backoff), `APP_UI_UPDATE_INTERVAL`, `APP_UI_GITHUB_TOKEN`, `APP_UI_ASSET_SHA256`
- [x] `/app/metrics` (`src/sysmetrics.rs`)
- [x] Docker image + release binary (amd64/arm64): `Dockerfile`, `.github/workflows/ci.yml` + `release.yml` (rc.1 dirilis, workflow hijau; image arm64 belum pernah dijalankan)

## Kompatibilitas config GOWA

- [x] `WHATSAPP_PROXY` (SOCKS5/HTTP/HTTPS untuk WebSocket + media; `src/wa/proxy.rs`)
- [x] `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING` (webhook `message` untuk pesan kirim lewat API)
- [x] `APP_TIMEZONE` (timestamp respons REST chat/pesan/newsletter)
- [x] `APP_TRUSTED_PROXIES` (`qr_link`/`file_url` di balik reverse proxy TLS; `src/http/forwarded.rs`)
- [x] `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL`
- [x] `WHATSAPP_IGNORE_STATUS_MEDIA`
- [x] `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS`
- [x] `APP_TRUSTED_ORIGINS` + browser origin guard (`CROSS_SITE_REQUEST_BLOCKED`, `src/http/origin.rs`)
- [x] `WHATSAPP_FULL_HISTORY_SYNC|DAYS|SIZE_MB` (pairing `DESKTOP` + `RequireFullSync`; potongan `FULL` disimpan)

## GOWA v10.2.0 & Native VoIP

- [x] Update snapshot `docs/upstream/` ke GOWA `v10.2.0` + bump `whatsapp-rust` (`0.8.0`)
- [x] Unified `device_id`, hapus legacy `/app/*` per-device, `/devices/{id}/login/code` body JSON, `409 DEVICE_NOT_READY`
- [x] Proxy per-device (`GET/PUT /devices/{id}/proxy`, `POST /devices/{id}/proxy/check`) & `APP_STATICS_REQUIRE_AUTH`
- [x] Pagination standar `{data, pagination}` + validasi query ketat + schema `snake_case` (`/group/info`, `/user/my/groups`, `/user/info`)
- [x] Webhook v10 (`device_id` + `device_jid`, hapus `session_id`, `X-Webhook-*`, `WHATSAPP_WEBHOOK_MAX_ATTEMPTS|RETRY_DELAY|TIMEOUT|HEADERS`, per-device `webhook_headers`, `mentions_everyone`, `group_mentions`, `device.paired|connected|disconnected`, `call.accept|reject|terminate`)
- [x] Endpoint baru: `POST /chat/{jid}/read`, `POST /message/{id}/pin|unpin`, `POST /user/block|unblock`, `GET /user/my/blocklist`, `GET /call/logs`, `GET /metrics` (Prometheus), `Idempotency-Key`
- [x] Native VoIP (`v10.2.0`, `whatsapp-rust` `voip-mlow` + `voip-relay-native`): `WHATSAPP_VOIP_ENABLED`, `/call/start|answer|hangup|status|media|recording`, WebSocket `/call/audio`

## Mode WAHA (`ruwa waha`)

Kontrak: `docs/upstream/waha/` (WAHA `2026.11.1`). Satu mode per proses; storage sama dengan `rest`.

- [x] Snapshot kontrak WAHA (`openapi.json` + `webhooks`, `waha.env.example`)
- [x] Refactor `server.rs`: `EngineOptions` + `Engine::start/serve` dipakai bersama
- [x] Tahap 1 — inti: abstraksi sink event, `Command::Waha` + `WahaConfig`, auth `X-Api-Key`, konversi `@c.us`/message id, `/api/sessions/*`, `/api/{session}/auth/qr|request-code`, `sendText|Image|File|Voice|Video|Location|ContactVcard|Poll`, `sendSeen`, typing, `reaction`, webhook `message|message.any|message.ack|session.status|message.reaction|message.revoked|message.edited`
- [x] Tahap 2 — chats/messages, contacts, groups, presence, profile + event `group.v2.*`, `presence.update`, `poll.vote`, `call.*`
- [x] Tahap 3 — labels (7 endpoint + `label.upsert|deleted|chat.added|chat.deleted`), lids (4), status (6), channels (14; `search/by-view|by-text` 501), events (`POST /api/{session}/events` + `event.response(.failed)`)
- [x] Tahap 4 — observability (`server/status|environment|stop`), media (`media/convert/voice|video`), proxy (`/api/proxy/info|probe/*` + `/api/sessions/{session}/proxy/*`, 10), `sessions/{session}/timelock|capping` + `me.reachoutTimelock|messageCapping` dan WORKING yang diterbitkan ulang di `session.status`
- Di luar scope: `/api/screenshot` (WEBJS), `sendButtons|sendList`, `server/debug`, `_data` mentah, dashboard WAHA, passkey (`auth/passkey*`), Api Keys (`/api/keys*`), Apps (`/api/apps*`), `/mcp`

## Fase 5 — Opsional

- [ ] Passkey login, `/send/interactive`
- [ ] Spike migrasi sesi whatsmeow (fitur `legacy-session-interop`)
- [ ] Backend Postgres
- [ ] MCP server

## Konvensi kerja

- Satu PR/commit per endpoint group; tiap endpoint wajib punya contract test.
- Adapter `wa/` adalah satu-satunya modul yang meng-import `whatsapp_rust` langsung,
  supaya update rev library terlokalisasi.
- Update rev whatsapp-rust: cek changelog, jalankan seluruh test + smoke test pairing.
