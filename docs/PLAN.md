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
- [x] `/newsletter/message-updates|directory` + event `newsletter.joined|left|mute` (dari `Event::MexNotification`; sudah diuji akun nyata)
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

## GOWA v10.8.0

Acuan: release notes `v10.3.0`–`v10.8.0` + diff `docs/upstream/` `v10.2.0` → `v10.8.0`.

- Langkah 1 — snapshot + perubahan perilaku tanpa endpoint/tabel baru:
  - [x] Snapshot `docs/upstream/` ke `v10.8.0` (`d65f2149`)
  - [x] `WHATSAPP_ACCOUNT_VALIDATION` dihapus (`v10.6.0`): env diabaikan, flag `--account-validation` ditolak saat start; jalur kirim selalu lookup nomor kecuali LID sudah diketahui (`registeredRecipient`, tak terdaftar → `400 INVALID_JID` `recipient is not on WhatsApp: <nomor>`); jalur lain (user, grup, chat) tanpa lookup; mention yang gagal lookup (bukan "tak terdaftar") tetap dipakai
  - [x] `WHATSAPP_WEBHOOK_RETRY_DELAY` dihapus (`v10.4.0`): env diabaikan, flag `--webhook-retry-delay` ditolak; retry pakai equal jitter (0,5–1 s, berlipat dua, maks 30–60 s) per URL
  - [x] `GET /app/info`: 12 flag fitur baru (`false` sampai fiturnya ada) + `webhook_headers: true`
  - [x] `POST /send/chat-presence` memakai LID kontak bila diketahui (`v10.7.0`)
  - [x] `WHATSAPP_AUTO_MARK_READ` melewati `status@broadcast` (`v10.8.0`)
  - [x] `POST /message/{id}/pin`: `duration` tanpa default (hanya anotasi OpenAPI; server tetap 7 hari, tak ada perubahan)
  - [x] Nama dokumen dari URL di-percent-decode (`v10.6.0`, sudah sejak awal); URL link/media/sticker ber-userinfo harus HTTPS (`v10.5.0`, GOWA `httpURL`; mode WAHA tetap longgar); header `X-Device-Id` = `QueryUnescape` (`+` → spasi)
- Langkah 2 — endpoint yang bisa memakai ulang kode WAHA:
  - [x] Labels: `GET|POST /labels`, `PATCH|DELETE /labels/{label_id}`, `POST /chat/{chat_jid}/label`, `GET /chats?label_id|include_labels`, `include_labels` di `/chat/{jid}/messages` (dari proyeksi label SDK, tanpa tabel sendiri)
  - [x] `POST /chat/{chat_jid}/mute` (`8h`/`1 minggu`/selamanya, `muted_until`), `POST /chat/{chat_jid}/delete` (app-state berjangkar pesan terbaru lintas alias PN/LID, lalu bersih-bersih lokal; log panggilan tetap)
  - [x] `POST /message/{message_id}/poll-vote` + tabel `poll_definitions` + objek `poll` di webhook `message` (v10.5.0)
  - [x] `POST /group/member-add-mode`, `POST /group/join-approval`, `GET /user/my/groups?participants=true` (+ `search` dan urut nama yang sudah ada sejak v10.2.0)
  - [x] `POST /user/about`, `DELETE /user/avatar`, `is_business` di `/devices/{id}/status` (disimpan di registry saat pairing)
  - [x] `POST /newsletter/create|mute|unmute`
  - [x] `/send/link` preview kustom (`preview_title|description|thumbnail_url`), styling status teks (`background_color|text_color|font`)
  - [x] `WHATSAPP_WEBHOOK_INCLUDE_RAW` (`payload.raw.info|message`; protojson via `prost-reflect` + `src/wa/whatsapp.desc`)
- [x] Langkah 3 — `POST /send/interactive` (tombol, daftar, minta lokasi, carousel; node `<biz>` sama dengan GOWA) — diuji di HP 2026-12-22, di grup 2026-12-25
  - [x] `send_location` memakai node `<biz>` GOWA (fork SDK) — tampil di HP 2026-12-24
  - [x] Lepas fork SDK (PR upstream #2508 diterima) — 2026-12-25
  - [x] Carousel tampil di HP bila kartunya seragam (kartu campuran "tidak didukung" di Android)
  - [x] Webhook pesan bisnis masuk dan balasannya (`template`, `buttons`, `product`, `list`, `order`, `selection`, `interactive_reply`, `interactive`)
  - [x] Metadata webhook `message` lain: `media_info`, `conversion`, `referral` (juga `referral_metadata` di `/chat/{jid}/messages`), `forwarding_score`, `mentioned_jids`, `expiration`, `album`/`album_id`, `interactive_media`; `removed_reaction` di `message.reaction`; `speed_in_mps` + arah di `location`
  - [x] `group.info` lengkap: satu event per notifikasi dengan `changes` dan `changed_by`; `name`, `topic`, `picture`, `locked`, `announce`, `ephemeral`, `join_approval`, `invite_link`, `deleted`, `suspended`
  - [x] `device.disconnected` dengan `reason` `stream_replaced`, `connect_failure` (+ `code`, `message`), `client_outdated`
- [x] Langkah 4 — send pacing: `WHATSAPP_SEND_PACING_*`, `429 SEND_PACING_LIMITED` + `Retry-After`, cooldown 15 menit setelah 5 penolakan; jadwal ditunda tanpa memakai jatah percobaan — diuji akun nyata 2026-12-25 (kecuali jatah percakapan baru)
- [x] Langkah 5 — Blast (`/send/blasts*`, 7 path) + `sender_ref` di `/devices` — diuji akun nyata 2026-12-24 (teks, gambar, jeda, restart)
- [x] Channel: `GET /newsletter/directory|message-updates`, webhook `newsletter.joined|left|mute` — diuji akun nyata 2026-12-25
- Di luar scope: `/call/video` (butuh worker bertanda tangan GOWA), Postgres (`DB_URI`, `CHAT_STORAGE_URI`), media S3 (`MEDIA_STORAGE`, `S3_*`), Chatwoot

## GOWA v10.11.0

Acuan: release notes `v10.9.0`–`v10.11.0` + diff `docs/upstream/` `v10.8.0` → `v10.11.0` (`ab9753d3`).

- [x] Snapshot `docs/upstream/` diperbarui ke `v10.11.0` (`ab9753d3`)
- [x] Refactor kode error generik HTTP 400 (`BAD_REQUEST`, `INVALID_REQUEST`, `INVALID_GROUP_ID`) ke `VALIDATION_ERROR` (`v10.9.0`)
- [x] `GET /ws?device_id=...&events=...`: streaming frame `WEBHOOK_EVENT` per device, `events=*`, strip `payload.raw` & gating `whatsapp:session` untuk Device API key, flag `/app/info` `ws_events: true` (`v10.9.0`–`v10.10.0`)
- [x] `device.qr` (hanya dikirim bila didaftarkan eksplisit) + `sequence` monotonik pada `device.qr` & `device.paired` (`v10.10.0`)
- [x] Device API keys: migrasi `000013_device_api_keys`, `POST|DELETE /devices/{device_id}/api-key`, `POST /devices/{device_id}/api-key/rotate`, `GET /devices?include_api_key_scopes=true`, Bearer & `Sec-WebSocket-Protocol: gowa.device, <key>`, enforcement penuh `x-device-scopes` + signed `/statics` (`device_id` + HMAC `sig`) (`v10.10.0`)
- [x] `POST /user/my/privacy` (+ 10 field pada `GET /user/my/privacy`), `GET /user/lid` (`503 RECIPIENT_LOOKUP_FAILED`), `as_note=true` pada `POST /send/video` (`ptv_message`, `video_note: true`), `action=recording` pada `POST /send/chat-presence`, `name` & `address` opsional pada `POST /send/location` (`v10.9.0`–`v10.10.0`)
- [x] `POST /group/participants`: fallback private group invite (`send_invite`, `invite_caption`, `add_request`) + caption `Group Invite Message` di webhook `body` (`v10.9.0`)
- [x] `GET /call/status?details=true` (`end_reason`, `end_code`) & `call.offer` (`is_call_ended`, `terminate_reason`) (`v10.10.0`)
- [x] `POST /send/interactive-reply` (experimental: `list`, `buttons`/`button`, `template`/`template_button`, `native_flow`), `reply_kind` & `params` (maks 8192 byte) di webhook tombol bisnis (`v10.11.0`)
- [x] Event `chat.archive` (app-state sync, timestamp milidetik UTC) + `WHATSAPP_SEND_PACING_PER_MINUTE` (rolling 60 dtk) + `WHATSAPP_SEND_EXACT_NUMBER` + `503 RECIPIENT_LOOKUP_FAILED` (`v10.11.0`)
- [x] Golden test (`chat.archive`, `device.qr`, `call.offer` ended, `group_invite_message`, native-flow `params`) & contract test HTTP/WebSocket lengkap
- Di luar scope: Chatwoot per-device `sign_msg`/`sign_delimiter`, MCP OAuth, Passkey, `/call/video`, CLI installer/doctor

## GOWA v10.12.0 & SDK Upgrade

- [x] Snapshot `docs/upstream/` diperbarui ke `v10.12.0` (`5d29c9e6`) & `whatsapp-rust` naik ke `16bb356c` (+ refresh `src/wa/whatsapp.desc`)
- [x] Group Status: flag `group_status: true` di `/app/info`, `as_group_status` pada `POST /send/message|image|video` (`GROUP_ADMIN_REQUIRED` 403 untuk grup announce-only) & `POST /message/{id}/revoke`, `is_group_status` pada webhook `message` + `context_metadata` + `WHATSAPP_IGNORE_STATUS_MEDIA`
- [x] Linked Messages: `association: { type, parent_id }` pada webhook `message` + `context_metadata`, dan `payload.raw.message` mempertahankan wrapper `associatedChildMessage`
- [x] Golden test (`Group Status`, `Linked Messages`) & HTTP contract test

## Mode WAHA (`ruwa waha`)

Kontrak: `docs/upstream/waha/` (WAHA `2026.11.1`). Satu mode per proses; storage sama dengan `rest`.

- [x] Snapshot kontrak WAHA (`openapi.json` + `webhooks`, `waha.env.example`)
- [x] Refactor `server.rs`: `EngineOptions` + `Engine::start/serve` dipakai bersama
- [x] Tahap 1 — inti: abstraksi sink event, `Command::Waha` + `WahaConfig`, auth `X-Api-Key`, konversi `@c.us`/message id, `/api/sessions/*`, `/api/{session}/auth/qr|request-code`, `sendText|Image|File|Voice|Video|Location|ContactVcard|Poll`, `sendSeen`, typing, `reaction`, webhook `message|message.any|message.ack|session.status|message.reaction|message.revoked|message.edited`
- [x] Tahap 2 — chats/messages, contacts, groups, presence, profile + event `group.v2.*`, `presence.update`, `poll.vote`, `call.*`
- [x] Tahap 3 — labels (7 endpoint + `label.upsert|deleted|chat.added|chat.deleted`), lids (4), status (6), channels (14; `search/by-view|by-text` sejak 2026-12-25), events (`POST /api/{session}/events` + `event.response(.failed)`)
- [x] Tahap 4 — observability (`server/status|environment|stop`), media (`media/convert/voice|video`), proxy (`/api/proxy/info|probe/*` + `/api/sessions/{session}/proxy/*`, 10), `sessions/{session}/timelock|capping` + `me.reachoutTimelock|messageCapping` dan WORKING yang diterbitkan ulang di `session.status`
- Di luar scope: `/api/screenshot` (WEBJS), `sendButtons|sendList`, `server/debug`, `_data` mentah, dashboard WAHA, passkey (`auth/passkey*`), Api Keys (`/api/keys*`), Apps (`/api/apps*`), `/mcp`

## Fase 5 — Opsional

- [ ] Passkey login (`/send/interactive` pindah ke bagian GOWA v10.8.0)
- [ ] Spike migrasi sesi whatsmeow (fitur `legacy-session-interop`)
- [ ] Backend Postgres
- [ ] MCP server

## Konvensi kerja

- Satu PR/commit per endpoint group; tiap endpoint wajib punya contract test.
- Adapter `wa/` adalah satu-satunya modul yang meng-import `whatsapp_rust` langsung,
  supaya update rev library terlokalisasi.
- Update rev whatsapp-rust: cek changelog, jalankan seluruh test + smoke test pairing.
