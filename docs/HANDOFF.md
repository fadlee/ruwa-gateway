# HANDOFF

> Dokumen serah-terima kerja. **Wajib diperbarui setiap selesai satu unit kerja**
> (fitur, fix, keputusan, atau sesi berakhir). Entri terbaru di atas.
> Baca ini dulu sebelum mulai kerja; lalu [PLAN.md](PLAN.md) dan [SPEC.md](SPEC.md).

## Status saat ini

- **Fase aktif**: pre-release `v0.4.0-rc.2` (2026-12-31, GOWA `v10.11.0`; rilis stabil terakhir `v0.3.0`, 2026-12-25). Sinkronisasi ke **GOWA `v10.11.0`** selesai di sisi kode dan test (`PLAN.md` bagian "GOWA v10.11.0"); tinggal uji live sebelum `v0.4.0`. Sinkronisasi ke **GOWA `v10.8.0`** selesai (checklist di `PLAN.md` bagian "GOWA v10.8.0"). **Langkah 1 selesai**: snapshot `docs/upstream/` = `v10.8.0`; validasi akun dihapus (jalur kirim selalu lookup nomor kecuali LID diketahui, jalur lain tanpa lookup); retry webhook equal jitter + batas waktu per URL; `--account-validation` dan `--webhook-retry-delay` ditolak saat start; flag baru `GET /app/info` + `webhook_headers: true`; chat-presence ke LID; auto-mark-read melewati status; `X-Device-Id` `+` → spasi; URL `http://` ber-userinfo ditolak di mode GOWA. **Langkah 2 sebagian**: `POST /user/about`, `DELETE /user/avatar`, `POST /chat/{jid}/mute|delete`, `POST /group/member-add-mode|join-approval`, `GET /user/my/groups?participants|search`, `is_business` di status device, `POST /newsletter/create|mute|unmute`, preview link kustom, styling status teks (flag `/app/info` terkait = `true`). Poll: `POST /message/{id}/poll-vote`, tabel `poll_definitions`, objek `poll` di webhook `message`. Labels: `/labels*`, `POST /chat/{jid}/label`, `label_id`/`include_labels`. `WHATSAPP_WEBHOOK_INCLUDE_RAW` (protojson via `prost-reflect`). **Langkah 2 selesai.** **Langkah 3**: `POST /send/interactive` sudah diuji di HP (2026-12-22): quick reply, CTA, daftar, `send_location`, dan carousel berkartu seragam jalan (`send_location` sejak 2026-12-24). Webhook pesan bisnis masuk dan balasannya (`template`, `buttons`, `product`, `selection`, `interactive_reply`, `interactive`) sudah ada. **Langkah 4 selesai di sisi kode**: send pacing (`src/device/pacing.rs`, mati secara default). **Langkah 5 (Blast) selesai di sisi kode** (2026-12-24): `/send/blasts*` 7 path + `sender_ref`; teks, gambar, jeda, dan restart sudah diuji dengan akun nyata. Channel: direktori, hitungan pesan, dan webhook `newsletter.joined|left|mute` selesai dan diuji.
- Migrasi penuh ke **GOWA `v10.2.0`** (Tahap A + B) tuntas di sisi kode:
  - **Kontrak v10.0–v10.1**: unified `device_id` (REST, WS `/ws?device_id=...`, webhook `device_id` + `device_jid`, hapus `session_id` dan legacy `/app/*` per-device), `POST /devices/{id}/login/code` via JSON body, `409 DEVICE_NOT_READY`, `GET /app/info` (`login_code_body`, `device_proxy`, `statics_require_auth`, `voip`), proxy per-device (`GET/PUT /devices/{id}/proxy`, `POST /devices/{id}/proxy/check`), `APP_STATICS_REQUIRE_AUTH`, pagination standar `{data, pagination}` dengan validasi ketat, schema `snake_case` (`/group/info`, `/user/my/groups`, `/user/info`), webhook v10 (`X-Webhook-*`, `WHATSAPP_WEBHOOK_MAX_ATTEMPTS|RETRY_DELAY|TIMEOUT|HEADERS`, per-device `webhook_headers` + masking `*_set`, `mentions_everyone`, `group_mentions`, `device.paired|connected|disconnected`, `call.accept|reject|terminate`), endpoint baru (`POST /chat/{jid}/read`, `POST /message/{id}/pin|unpin`, `POST /user/block|unblock`, `GET /user/my/blocklist`, `GET /call/logs`, `GET /metrics` Prometheus), dan `Idempotency-Key`.
  - **Voice Calls / VoIP (`v10.2.0`)**: diimplementasikan native di atas `whatsapp-rust` (`voip-mlow` + `voip-relay-native`, pure Rust tanpa binary eksternal): `WHATSAPP_VOIP_ENABLED`, `POST /call/start|answer|hangup|media`, `GET /call/status|recording`, dan live audio WebSocket `GET /call/audio` (16 kHz mono s16le 60 ms PCM, playback WAV/MP3 via `ffmpeg`, recording WAV di memori TTL 10 menit).
  - **Browser origin guard + `APP_TRUSTED_ORIGINS`** (`v10.2.0`): 403 `CROSS_SITE_REQUEST_BLOCKED` untuk request pengubah state lintas origin, termasuk upgrade `/ws` dan `/call/audio`.
  - Yang masih di luar scope v1: Chatwoot, MCP OAuth, Passkey, `/call/video`, Postgres, media S3.
- **Subcommand**: `ruwa-gateway gowa` (mode GOWA; `rest` tetap alias) **atau** `ruwa-gateway waha`.
- **Mode WAHA (`ruwa waha`)**: tahap 1 selesai (kode di `src/waha/`, kontrak `docs/upstream/waha/` WAHA `2026.11.1`): auth `X-Api-Key`, `/api/sessions/*` (+ deprecated `start|stop|logout`), `/api/{session}/auth/qr|request-code`, `sendText` (POST/GET), `sendImage|File|Voice|Video|Location|ContactVcard|Poll`, `sendSeen`, `start|stopTyping`, `PUT /api/reaction`, `contacts/check-exists` + `checkNumberStatus`, `/ping`, `/health`, `/api/version`, `/api/server/version`, `/api/files/*`; webhook `session.status`, `message`, `message.any`, `message.ack(.group)`, `message.reaction`, `message.revoked`, `message.edited` (global `WHATSAPP_HOOK_*` + `config.webhooks` per sesi, HMAC sha512, retry). Smoke test lokal: STARTING → SCAN_QR_CODE, QR PNG/base64/raw, stop, webhook `session.status` terkirim. Belum diuji dengan akun yang benar-benar login.
  - **Tahap 4 selesai** (kode + test + smoke test server lokal dengan akun nyata, lihat Log): observability (`GET /api/server/status|environment`, `POST /api/server/stop`), media (`POST /api/{session}/media/convert/voice|video`), proxy (`POST /api/proxy/info|probe/connect|http|exit-ip|websocket` dan versi per sesi `POST /api/sessions/{session}/proxy/*`), `GET /api/sessions/{session}/timelock|capping`; `me` kini membawa `reachoutTimelock` + `messageCapping`, dan perubahannya menerbitkan ulang WORKING di `session.status` (`data`). Dengan ini seluruh path WAHA di luar scope (Apps, Api Keys, MCP, passkey, screenshot, debug, buttons/list) sudah tercakup.
  - **Tahap 3 selesai** (kode + test; seluruhnya sudah diuji akun nyata, lihat Log): labels (`/api/{session}/labels*`, 7 endpoint), lids (`/api/{session}/lids*`, 4), status (`/api/{session}/status/*`, 6), channels (`/api/{session}/channels*`, 14), events (`POST /api/{session}/events`); webhook `label.upsert|deleted`, `label.chat.added|deleted`, `event.response(.failed)`.
  - **Tahap 2 selesai** (seluruhnya sudah diuji akun nyata, lihat Log): profile (`/api/{session}/profile*`), presence (`POST|GET /api/{session}/presence*`, subscribe), `calls/reject`, contacts (`/api/contacts/*`, `PUT /api/{session}/contacts/{id}`), chatting tambahan (`sendSticker`, `send/link-custom-preview`, `forwardMessage`, `PUT /api/star`, `reply`, `new-message-id`, `sendPollVote`), chats (16 endpoint `/api/{session}/chats*` + deprecated `GET /api/messages`), groups (39 endpoint `/api/{session}/groups*`); event `presence.update`, `call.received|accepted|rejected`, `poll.vote(.failed)`, `group.v2.join|leave|update|participants|participants.join-request|participants.tag`.
- **whatsapp-rust rev**: upstream `oxidezap/whatsapp-rust` `16bb356caad98d42c33ffa49f9dcd13dbc3fec53` (v0.9.0 + perbaikan sampai #2604); fitur `voip-mlow` + `voip-relay-native`
- **GOWA acuan**: `v10.12.0` (`5d29c9e6af5ee3b6101a0a736a4504db04f035aa`, snapshot di `docs/upstream/`); 141 dari 151 operasi kontrak ada; sisanya di luar scope (Chatwoot, passkey, `/call/video`)

## Langkah berikutnya

### 2027-01-02 — Sync GOWA v10.12.0 & upgrade `whatsapp-rust` ke `16bb356c`
- Upgrade `whatsapp-rust` (`a69d3e2a` → `16bb356c`, +92 commits sampai #2604) dan refresh `src/wa/whatsapp.desc`; penyesuaian tipe baru (`MessageSecret`, `PollOptionHash`, `JpegThumbnail`, `AudioWaveform`, `StreamingSidecar`, `ProfilePictureBytes`, `AppStateSyncOrigin`, `IncomingCall::is_call_ended()`/`terminate_reason()`, `AddressingMode`). MSRV tetap Rust 1.95.
- Snapshot `docs/upstream/` diperbarui ke GOWA `v10.12.0` (`5d29c9e6`).
- **Group Status**: flag `group_status: true` di `/app/info`, `as_group_status` di `POST /send/message|image|video` (`group_status_message_v2`, cek `403 GROUP_ADMIN_REQUIRED` pada grup announce-only, mengizinkan `allow_reshare` dan styling teks), `as_group_status` di `POST /message/{id}/revoke`, `is_group_status: true` di webhook `message` + `context_metadata` + `WHATSAPP_IGNORE_STATUS_MEDIA`.
- **Linked Messages**: `association: { type, parent_id }` di webhook `message` + `context_metadata`, dan `payload.raw.message` mempertahankan wrapper `associatedChildMessage`.
- Golden test `group_status_matches_doc`, `linked_messages_match_doc`, serta contract test di `tests/http.rs`.

### 2026-12-31 — Perbaikan runner macOS Release & pre-release `v0.4.0-rc.2`
- `v0.4.0-rc.1` gagal 3x berturut-turut di job `macos` (`macos-15`, timeout antre 15 menit akibat kapasitas pool macOS arm64 GitHub penuh).
- `release.yml` (`939640a`): memindahkan `macos` ke `macos-15-intel` (pool x86_64 terpisah; cross-compile kedua target `x86_64-apple-darwin` & `aarch64-apple-darwin`, cache key `release-darwin-${{ runner.arch }}`, cek versi dinamis per `uname -m`) dan melepas `macos` dari `docker.needs` karena Docker hanya memakai `binary-linux-*`.
- Latihan `workflow_dispatch` di `main` (`52864117701`) lulus 100% hijau semua platform termasuk `build darwin (amd64, arm64)` (55m12s cold build, cache tersimpan di `main`) dan `docker image` (52s).
- Menerbitkan tag `v0.4.0-rc.2` untuk publikasi GitHub pre-release + Docker image `0.4.0-rc.2`.

### 2026-12-29 — Sinkronisasi GOWA v10.8.0 → v10.11.0
- Snapshot `docs/upstream/` diperbarui ke GOWA **`v10.11.0`** (`ab9753d3eb0f917332937a5ff965eab0880db6c6`).
- Refactor error code generik HTTP 400 (`BAD_REQUEST`, `INVALID_REQUEST`, `INVALID_GROUP_ID`) ke `VALIDATION_ERROR` di `devices.rs`, `chat.rs`, `group.rs`, `newsletter.rs`, dan `tests/http.rs`.
- Fitur cepat GOWA: event webhook `chat.archive` (app-state sync, timestamp ms UTC), `POST /user/my/privacy` (+ semua 10 field pada `GET /user/my/privacy`), `GET /user/lid` (cache + lookup `is_on_whatsapp`/`get_user_info`, `503 RECIPIENT_LOOKUP_FAILED`), `as_note=true` pada `POST /send/video` (`ptv_message`), `action=recording` pada `POST /send/chat-presence`, serta `reply_kind` pada tombol `quick_reply` (`buttons`/`template`/`native_flow`) di `src/wa/business.rs`.
- WebSocket event streaming & `device.qr`: `Hub` ditambah `event_tx` dan `disconnect_tx`; `Dispatcher::send` menerbitkan ke WS sebelum filter HTTP; `GET /ws?device_id=...&events=...` mengirim frame `WEBHOOK_EVENT`; `device.qr` wajib didaftarkan eksplisit di `WHATSAPP_WEBHOOK_EVENTS`/`webhook_events` dan membawa `sequence` monotonik (begitu juga `device.paired`); `/app/info` menambah `ws_events: true` dan `video_note: true`.
- Device API keys: migrasi `2026-12-29-000013_device_api_keys` (`api_key_hash`, `api_key_scopes`), auth Bearer & `Sec-WebSocket-Protocol: gowa.device, <key>` di `src/http/auth.rs`, isolasi device & enforcement penuh `x-device-scopes` di `src/http/scopes.rs` + `src/http/device_scope.rs` (kode `ACCESS_DENIED`, `DEVICE_API_NOT_CONFIGURED`, `INVALID_DEVICE_API_SCOPES`, `DEVICE_API_KEY_CONFLICT`), signed `/statics` URL (`device_id` + HMAC `sig` terikat secret proses, key hash, dan JID) wajib saat ada key aktif, endpoint `POST|DELETE /devices/{device_id}/api-key`, `POST /devices/{device_id}/api-key/rotate`, dan `GET /devices?include_api_key_scopes=true`.
- `POST /send/interactive-reply` (experimental): validasi `list|buttons|template|native_flow` (+ alias `button|template_button`), lookup pesan menu di chat storage, dan kirim `ListResponseMessage` / `ButtonsResponseMessage` / `TemplateButtonReplyMessage` / `InteractiveResponseMessage`; `params` objek JSON (maks 8192 byte) untuk tombol native-flow non-`quick_reply`/`single_select`.
- Parity sisa `v10.9.0`–`v10.11.0`: `name` & `address` opsional di `POST /send/location`, `WHATSAPP_SEND_PACING_PER_MINUTE` (rolling 60 dtk di `SendPacing`) & `WHATSAPP_SEND_EXACT_NUMBER` (+ `503 RECIPIENT_LOOKUP_FAILED` saat lookup gagal), private group invite fallback (`send_invite`/`invite_caption`/`add_request`) di `POST /group/participants` + ekstraksi caption `Group Invite Message`, `GET /call/status?details=true` (`end_reason`, `end_code`) & `call.offer` (`is_call_ended`, `terminate_reason`). Checklist **GOWA v10.11.0** ditambahkan di `docs/PLAN.md`.
- Verifikasi: `cargo fmt`, `cargo clippy --all-targets` bersih (0 warning), seluruh unit test (`src/lib.rs`) dan contract test (`tests/http.rs`) hijau. Belum diuji live: `device.qr`, Device API key, `POST /user/my/privacy`, `GET /user/lid`, `as_note`, `recording`, `POST /send/interactive-reply`, `chat.archive`, `send_invite`, dan `call/status?details=true`.

0. Webhook v10.8.0 yang belum pernah terlihat di akun nyata: `device.disconnected` dengan `stream_replaced`, `connect_failure`, `client_outdated` (hanya test otomatis).
1. SDK: amati kirim ulang pesan grup (#2467) di pemakaian sehari-hari; belum pernah terpicu di akun nyata. Tandanya anggota grup lama melihat "Menunggu pesan ini". Bila terjadi, kembali ke `6ccf02b1` aman (skema DB sama). Fork `fadlee/whatsapp-rust` tidak dipakai rilis mana pun; hanya commit `1363187`–`b74aa37` yang mengambil SDK dari sana, jadi commit itu tak bisa dikompilasi lagi bila fork dihapus.
2. Sisa uji akun nyata GOWA v10.8.0: batas kontak baru pada send pacing (`MANUAL-TEST.md` §11; butuh nomor yang belum pernah dihubungi); ikon mute channel (lihat Log 2026-12-22). Sisa Blast (`MANUAL-TEST.md` §12): `preview` hanya dengan CSV. `/send/interactive` juga dasar untuk ide mode `ruwa waba`.
3. WAHA: cek timelock aktif bila akun uji suatu saat kena 463.
4. Uji live riwayat penuh: `WHATSAPP_FULL_HISTORY_SYNC=true` (`ruwa gowa`) atau sesi WAHA dengan `config.noweb.store.fullSync: true`; pairing slot **baru** (nomor kedua, jangan slot `default`), lalu cek potongan `FULL` masuk dan chat lama muncul di `/chats` + `/chat/{jid}/messages` (WAHA: `/api/{session}/chats`).
5. Rilis: kode penandatanganan APK sudah siap; tinggal **user** membuat kunci (`android/create-keystore.sh`), mengisi secret `ANDROID_KEYSTORE_BASE64` + `ANDROID_KEYSTORE_PASSWORD`, dan menyimpan cadangannya (`android/README.md` §3). Setelah itu jalankan workflow "Android APK" sekali, coba di HP, dan catat SHA-256 sertifikatnya di sini.

## Keputusan yang sudah diambil

| Tanggal | Keputusan | Alasan |
|---|---|---|
| 2026-12-26 | APK rilis = build **release** (bukan debug) dengan satu kunci tetap dari secret GitHub; workflow gagal bila secret kosong, tidak pernah memakai kunci sementara. Kunci tidak boleh diganti | Android hanya mau menimpa aplikasi dengan tanda tangan yang sama; build debug juga membuka data aplikasi lewat `adb run-as` |
| 2026-12-25 | Workflow Release: kedua build macOS dalam satu job `macos` (satu `cargo build` dengan dua `--target`), bukan dua entri matrix; nama arsip tetap | runner macOS sering habis dan GitHub membatalkan job yang antre 15 menit; satu job = sekali antre, dan proc macro cukup dikompilasi sekali |
| 2026-12-24 | Blast: penerima `sent` hanya bila server WhatsApp benar-benar meng-ack (ditunggu 60 dtk, bukan 5 dtk seperti kirim biasa); tanpa ack = `unknown` dan **tidak pernah** diulang. Tahap kirim dilacak lewat task-local `ATTEMPT` di `deliver_media` | sama dengan GOWA; mengulang kirim yang tak pasti berarti risiko pesan ganda |
| 2026-12-24 | Blast: waktu di tabel `blasts*` disimpan dalam **milidetik** (tabel lain detik); jeda dihitung dari akhir percobaan sebelumnya, per akun (`blast_cooldowns`, tidak ikut terhapus saat slot dihapus) | jeda minimum 2 dtk perlu presisi di bawah detik |
| 2026-12-24 | Error 463, `TemporaryBan`, dan `ReachoutTimelockUpdate` aktif menjeda semua Blast akun itu (`BlastStore::pause_account`); melanjutkan harus manual. Bila tulis DB gagal, akun tetap diblokir di memori sampai berhasil | sama dengan GOWA |
| 2026-12-24 | `DELETE /devices/{id}` kini memegang `login_lock` selama menghapus slot, jadwal, dan Blast | Blast yang dibuat bersamaan tidak boleh tertinggal lalu terkirim dari slot baru bernama sama |
| 2026-12-24 | `/send/interactive` tidak mengirim `<biz>` sendiri; SDK menurunkannya dari isi pesan. `send_location` = `native_flow v="2" name="send_location"` (PR upstream #2508). **Beda dari GOWA**: tombol lain juga membawa atribut privasi + `quality_control`, dan `privacy_mode_ts` dikurangi offset SDK; keduanya sudah tampil di HP | sebagai `mixed`, `send_location` di-ack server tetapi tak pernah sampai; upstream menolak `<biz>` dari pemanggil (PR #1296) |
| 2026-12-24 | Pesan bisnis dirender oleh `src/wa/business.rs` (port `business_message.go`) dan teks yang sama dipakai untuk `body` webhook, `quoted_body`, dan isi chat storage. **Perubahan perilaku**: `order.order_title` menjadi `order.title` dan field `list`/`order`/`location` yang bernilai nol eksplisit ikut dikirim | GOWA `v10.8.0`; `order_title` salah terhadap `webhook-payload.md`. Riwayat pesan mode WAHA memakai storage yang sama, jadi pesan bisnis di sana kini punya teks; payload live WAHA tidak berubah |
| 2026-12-22 | Forward media mengirim **tepat sekali**: upload ulang hanya sebelum kirim, bila `force_reupload` atau tujuan newsletter; kirim yang gagal langsung jadi error. Berlaku juga untuk `forwardMessage` WAHA (usecase sama) | GOWA `v10.8.0` `SendForward`: mencoba lagi setelah ack hilang bisa mengirim pesan dua kali. **Perubahan perilaku**: referensi media basi kini perlu `force_reupload: true` dari klien |
| 2026-12-22 | Send pacing hanya di jalur `deliver_media` (semua `/send/*`, forward, jadwal) dan auto-reply; reaksi, edit, hapus, dan poll-vote tidak dihitung. Mode WAHA selalu tanpa pacing (`DeviceOptions.pacing: None`) | sama dengan GOWA (`sendAndStore` + `sendAutoReply`); WAHA tidak punya fitur ini |
| 2026-12-22 | Ack yang tak datang dalam 5 dtk = "tidak pasti": tetap memakan jatah, tidak me-reset dan tidak menambah hitungan penolakan. Request yang dibatalkan klien di tengah kirim diperlakukan sama (`Drop` pada `Hold`) | API kita menganggap sukses setelah 5 dtk (GOWA menunggu lebih lama lalu error); nack yang datang lebih lambat dari itu tidak terhitung oleh pemutus 5 penolakan |
| 2026-12-22 | Umur akun = kolom `devices.last_paired_jid` + `paired_at` (migrasi `000011`), bertahan saat logout; device lama memakai `created_at`. Jangan dipakai untuk memulihkan sesi | sama dengan GOWA: nomor yang sama tetap umurnya, nomor lain mulai dari hari 1 |
| 2026-12-22 | (diganti 2026-12-24) `/send/interactive` tidak mengirim `extra_stanza_nodes`: node `<biz>` diturunkan SDK dari isi pesan (juga di dalam amplop view-once). **Beda dari GOWA**: `send_location` memakai `native_flow name="mixed" v="9"` (GOWA `name="send_location" v="2"`), dan pesan lain membawa atribut privasi + `quality_control` yang di GOWA hanya ada di `send_location` | SDK menolak `<biz>` kedua (`SendError::InvalidRequest`); uji live SDK menemukan sejumlah nama literal ditolak server (473/405) sedangkan `mixed` terkirim. `send_location` tidak termasuk yang mereka uji, jadi perlu dicek di HP |
| 2026-12-22 | `/send/interactive` mengabaikan `scheduled_at` dan langsung mengirim | sama dengan GOWA: field jadwal tidak ada di `InteractiveRequest` |
| 2026-12-21 | `is_business` disimpan di kolom registry `devices.is_business` (migrasi `000009`), diisi `business_account(platform, business_name)` saat `PairSuccess`, di-reset saat sesi dihapus; status = `is_logged_in && is_business` | whatsapp-rust tidak menyimpan `platform`/`business_name` (whatsmeow menyimpan di store); **device yang sudah dipasangkan sebelum versi ini melapor `false` sampai dipasangkan ulang** |
| 2026-12-21 | `POST /newsletter/mute|unmute` memakai `set_admin_mute` SDK (`MUTE_ADMIN_ACTIVITY`, tombol "Mute" pengikut di WA Web), bukan mutasi lama `mute/unmute` whatsmeow | SDK tidak punya mutasi lama; efek bagi pengguna sama (notifikasi update channel dibisukan) |
| 2026-12-21 | `POST /chat/{jid}/delete`: patch `delete_chat` dengan `messageRange` dari pesan terbaru (non-call) lintas alias PN/LID; tanpa pesan → waktu sekarang. Bersih-bersih lokal (`delete_chat_history`) hanya pesan dengan `timestamp <= through` **dan** `created_at <= mulai`, log panggilan tetap, reaksi/edit yatim ikut terhapus, baris chat dihapus bila tak ada pesan tersisa | GOWA `v10.5.0` `DeleteChatByDevice`; pesan yang masuk selama permintaan tidak ikut terhapus |
| 2026-12-21 | `GET /user/my/groups` kini memfilter `search` (nama/JID, tanpa beda huruf) dan mengurutkan nama lalu JID sebelum paginasi; `participants=true` menambah anggota halaman itu tanpa `display_name` | sudah ada sejak GOWA `v10.2.0` tapi belum diikuti ruwa; `participants` = `v10.8.0` |
| 2026-12-21 | Validasi akun mengikuti GOWA `v10.6.0`: `resolve_recipient` (semua endpoint) hanya parse + LID→PN; `send_recipient(…, lookup)` untuk 12 jalur kirim + forward + mention menambah `registered_recipient` (lewati bila LID nomor sudah diketahui, `is_on_whatsapp` 10 s, pakai `pn_jid` hasil lookup); tak terdaftar → `400 INVALID_JID` `recipient is not on WhatsApp: <nomor>`; mention: tak terdaftar dibuang, lookup gagal/timeout (anggaran bersama 10 s) dipakai apa adanya. `SendSettings { lookup_recipient, strict_urls }` (`SendSettings::GOWA` = keduanya `true`; WAHA keduanya `false`) | WAHA tidak pernah lookup dan menerima URL apa pun, jadi perilaku WAHA tetap; `Settings.account_validation` dan parameter `account_validation` di usecase non-kirim dihapus. **Perubahan perilaku `ruwa gowa`**: `WHATSAPP_ACCOUNT_VALIDATION=false` tak lagi mematikan lookup saat kirim, dan `/user/info`, grup, chat tak lagi menolak nomor tak terdaftar |
| 2026-12-21 | Opsi yang dihapus GOWA dihapus juga dari clap (`--account-validation`, `--webhook-retry-delay`): flag lama → gagal start, env lama diabaikan (clap tak membaca env tak dikenal) | sama dengan GOWA `v10.4.0`/`v10.6.0` ("GOWA will not start with this flag") |
| 2026-12-21 | Flag `/app/info` untuk fitur yang belum ada = `false` (bukan dihilangkan); `webhook_headers: true` (sudah didukung sejak v10.2, sebelumnya tak dikirim) | klien GOWA menganggap flag hilang/false = fitur tak tersedia; contract test memastikan semua key skema 10.8.0 ada |
| 2026-12-17 | Subcommand mode GOWA diganti `rest` → `gowa` (`Command::Gowa`), `rest` tetap diterima sebagai alias tersembunyi (clap `alias`, tak tampil di `--help`); `CMD` Docker kini `gowa`; dokumen dan komentar memakai `ruwa gowa` (entri log lama tetap `rest`) | permintaan user: nama mode sejajar (`ruwa gowa` / `ruwa waha`); alias menjaga skrip, unit systemd, dan `docker run … rest` dari rilis ≤ v0.1.2 tetap jalan |
| 2026-12-17 | WAHA `config.noweb.store.fullSync: true` → permintaan riwayat penuh yang sama (`DESKTOP` + `require_full_sync`, batas default GOWA 3650 hari / 10240 MB karena WAHA tak punya batas). Disimpan per slot di memori (`DeviceInstance::set_full_history`, mengalahkan opsi manager), diisi dari config saat sesi didaftarkan (create, muat ulang saat boot) dan saat `PUT`; nilai non-boolean diabaikan. Hanya berlaku untuk pairing berikutnya | WAHA mendokumentasikan `fullSync` untuk NOWEB ("tanpa ini hanya pesan 90 hari"); ruwa satu engine, jadi setting ini dihormati walau acuan event-nya GOWS (yang tak punya setting ini) |
| 2026-12-17 | `WHATSAPP_FULL_HISTORY_SYNC|DAYS|SIZE_MB` (`--full-history-sync|days|size-mb`): bila aktif, `DevicePropsOverride` saat pairing = `os` + `PlatformType::DESKTOP` + `require_full_sync` + `default_history_sync_config()` SDK dengan `full_sync_days_limit|size_mb_limit` (`device::instance::device_props`); hanya pairing baru; nilai < 1/bukan angka → gagal start (clap `range(1..)`). Mode WAHA tidak memakai env ini (`full_history: None`) tetapi memetakan `config.noweb.store.fullSync` (lihat keputusan berikutnya). Potongan history sync `FULL` **disimpan** ke chat storage dengan aturan gabung `ON_DEMAND` (tidak memundurkan `last_message_time`, arsip/expiration lama dipertahankan) | GOWA `history_sync_props.go` memakai `DESKTOP`, bukan baris `UWP` + `on_demand_ready` yang disarankan dokumentasi SDK; GOWA `processHistorySync` membuang `FULL` sehingga riwayat lama tak pernah tersimpan — di ruwa disimpan agar flag berguna (kontrak API tetap sama). Perubahan perilaku: tidak ada untuk default `false` |
| 2026-12-17 | Media ke newsletter meniru whatsmeow `UploadNewsletter` + `sendNewsletter` di `src/wa/newsletter.rs`: upload plaintext `POST https://{host}/newsletter/newsletter-{image|video|audio|document}/{token}?auth=&token=` (token = base64url **berpadding** sha256 plaintext, seperti Go `URLEncoding`; host/auth dari `refresh_media_conn`, request lewat `client.http_client()` sehingga proxy device ikut; 401/403 → sekali ulang dengan auth baru), respons `{url, direct_path, handle}`; pesan tanpa `media_key`/`file_enc_sha256`/`media_key_timestamp`; stanza `<message to type id media_id>` + `<plaintext mediatype>` + meta dibangun sendiri (`wacore::send::*_from_message`) dan dikirim `send_node`. Tipe `wa::media::Uploaded` (enkripsi opsional + `handle`) dan builder `wa::media::*_message` menggantikan `sdk::upload::UploadResponse`/`sdk::media::*` di usecase; `usecase::send::upload` kini menerima penerima; `deliver_media` memakai jalur stanza sendiri hanya bila penerima `@newsletter` dan ada handle (teks ke saluran tetap lewat SDK) | SDK tak punya upload tanpa enkripsi, `UploadResponse` `non_exhaustive` (tak bisa dibuat di luar SDK) dan builder-nya selalu menulis field enkripsi, `SendOptions` tak bisa menambah atribut `media_id`. Cakupan sama dengan GOWA `uploadMedia` (image, file, video, audio, sticker, forward); thumbnail link tidak di-upload di ruwa |
| 2026-12-17 | `APP_TRUSTED_ORIGINS` + browser origin guard GOWA `v10.2.0` (`src/http/origin.rs`): request POST/PUT/PATCH/DELETE serta GET pengubah (`/devices/{id}/login`, `/group/invite-link` dengan `reset` truthy, termasuk alias binder Fiber `reset[]`/`[]reset`/beda kapital/`on`) yang membawa `Origin`/`Referer` harus dari host request (http/https), `APP_TRUSTED_ORIGINS`, atau entri spesifik `APP_CORS_ALLOWED_ORIGINS`; tanpa keduanya lolos kecuali `Sec-Fetch-Site` same-site/cross-site, atau GET pengubah dari User-Agent `Mozilla/` tanpa metadata. Layer dipasang di dalam basic auth (401 dulu, baru 403); `/ws` dan `/call/audio` mengecek setelah cek upgrade/device dengan body `{code,message}`. Host = `forwarded::host` (`X-Forwarded-Host` hanya dari `APP_TRUSTED_PROXIES`, seperti Fiber `Host()`) | meniru `config/origin.go` + `middleware/origin.go` GOWA. Beda: URL MCP OAuth/Chatwoot tidak masuk allowlist (fitur tidak ada); guard hanya untuk route yang ada, jadi POST cross-site ke path tak dikenal → 404 (GOWA 403). **Perubahan perilaku**: dashboard di origin lain kini butuh `APP_TRUSTED_ORIGINS` |
| 2026-12-17 | WAHA tahap 4: probe proxy diimplementasikan sendiri di atas `ProxyDialer` (tunnel HTTP CONNECT / SOCKS5 + TLS rustls dari SDK) dan HTTP/1.1 mentah, bukan reqwest/ureq | perlu membedakan jawaban `CONNECT` (407 → `PROXY_AUTH_FAILED`, lainnya `PROXY_REJECTED`) dan timeout per tahap seperti `toProbeError` WAHA |
| 2026-12-17 | WAHA tahap 4: timelock + capping diambil sekali tiap `Connected` (seperti WhatsApp Web saat launch) selain dari event `ReachoutTimelockUpdate`; SDK tidak punya event push capping | GOWS menerima capping dari gows (push); tanpa ambil awal `me.messageCapping` selalu `null` |
| 2026-12-17 | WAHA `media/convert/voice` memakai `to_ogg_opus` yang sama dengan `sendVoice` (64k VBR voip), bukan resep WAHA (wav → libopus 32k + opustags); `convert/video` memakai resep WAHA persis (`to_whatsapp_mp4`) | satu jalur konversi suara untuk kirim dan convert; `opustags` bukan dependensi kita |
| 2026-12-17 | WAHA tahap 3: `channels/search/by-view|by-text` → 501 (sejak 2026-12-25 sudah berfungsi, lihat Log); `DELETE channels/{id}` diimplementasikan walau GOWS 501; `views|countries|categories` daftar statis salinan WAHA | konsisten dengan keputusan tahap 2 (fitur yang didukung SDK diimplementasikan) |
| 2026-12-17 | WAHA status tanpa `contacts`: audiens mengikuti privasi status akun seperti whatsmeow — allow list, atau semua kontak (storage chat, `person_contacts`) dikurangi deny list — plus nomor sendiri; dengan `contacts` → privasi `allowlist` | whatsapp-rust mewajibkan daftar penerima eksplisit (GOWS/whatsmeow mengisinya sendiri) |
| 2026-12-17 | Secret pesan event (RSVP) disimpan di tabel `waha_polls` (opsi `[]`), tanpa migrasi baru | kunci (sesi, message id) sama; dekripsi RSVP mencoba semua pasangan PN/LID pembuat × responden |
| 2026-12-17 | Builder media GOWA dipisah (`prepare_image`/`image_message`, `video_message`, `audio_message` di `usecase/send/media.rs`) dan dipakai status WAHA; perilaku `ruwa rest` tetap (hanya urutan resolve mention sebelum transcode, keduanya tak gagal) | status butuh pesan media yang sama tetapi dikirim lewat `client.status().send_raw` |
| 2026-12-16 | API WAHA dipilih lewat subcommand: `ruwa rest` (GOWA) **atau** `ruwa waha`; hanya satu mode aktif per proses, tidak pernah dua-duanya | auth, `/health`, webhook, dan env tiap mode berbeda; memisah mode menghindari campur aduk dan aturan "GOWA compatibility wins" tetap utuh di `rest` |
| 2026-12-16 | `ruwa waha` membaca nama env asli WAHA (`WHATSAPP_API_KEY`, `WHATSAPP_API_PORT`, `WHATSAPP_HOOK_*`, `WHATSAPP_PROXY_SERVER*`, …); opsi engine tanpa padanan WAHA tetap memakai nama GOWA/ruwa. Opsi bersama lewat struct internal `server::EngineOptions`, bukan struct clap yang di-flatten | `.env` WAHA bisa dipakai langsung; nama env per mode berbeda sehingga atribut `env` clap tidak bisa dibagi |
| 2026-12-16 | Kedua mode memakai storage yang sama (`storages/devices/<id>/`, `storages/ruwa.db`); `device_id` GOWA = `session` WAHA, sehingga pindah mode tidak perlu scan ulang. Config khusus WAHA per session (`config.webhooks`, `metadata`, …) disimpan terpisah (tabel `waha_sessions`) dan diabaikan mode `rest` | sesi tetap login lintas mode; satu proses per storage sehingga tak ada bentrok buka DB sesi. Sesi dari server GOWA/WAHA asli tetap tidak bisa diimpor |
| 2026-12-16 | Acuan pemetaan event/pesan WAHA = engine **GOWS** (berbasis whatsmeow); respons/webhook melaporkan `engine: "GOWS"`; `_data` hanya best-effort (`Info` ala whatsmeow + `Message` proto camelCase), tidak dijamin sama dengan GOWS | GOWS paling dekat dengan semantik whatsapp-rust; banyak flow (mis. n8n) membaca `_data.Info.PushName` |
| 2026-12-16 | Device layer melapor ke mode lain lewat `device::Observer` (channel `Observation`: event SDK, pesan masuk/terkirim, `Started`/`Stopped`); di `ruwa waha` webhook GOWA dimatikan (`Dispatcher::disabled()`), `include_outgoing` selalu aktif (pesan dari API → `message.any` `source: "api"`), dan `create_default`/`restore_paired` mati | mode WAHA memformat event sendiri tanpa menyentuh jalur GOWA; `ruwa rest` tetap `observer = None` |
| 2026-12-16 | Auto-start sesi WAHA saat boot: `waha_sessions.autostart` (di-set `true` oleh start, `false` oleh stop); `NULL` (belum pernah dikelola mode WAHA) → start bila sudah login; plus `WHATSAPP_RESTART_ALL_SESSIONS` dan `WHATSAPP_START_SESSION` (dibuat bila belum ada) | meniru WAHA "restart sesi yang tadinya jalan" dan sesi dari mode `rest` langsung jalan setelah pindah mode |
| 2026-12-16 | `WHATSAPP_FILES_FOLDER` default `storages/files` (WAHA: `/tmp/whatsapp-files`); file di `{folder}/{storage_key(session)}/{messageId}.{ext}`, dilayani `GET /api/files/{session}/{file}` (butuh API key), dihapus setelah `WHATSAPP_FILES_LIFETIME` (default 180 s, `0` = simpan) | semua state ruwa di bawah `storages/`; path sesi aman dari traversal |
| 2026-12-16 | Fitur `ring` whatsapp-rust diaktifkan di `Cargo.toml` | dengan `default-features = false` tanpa `ring`, transport SDK gagal `No rustls crypto provider configured` — WebSocket WhatsApp tidak pernah tersambung (berlaku juga untuk `ruwa rest`) |
| 2026-12-14 | VoIP (`v10.2.0`) memakai `whatsapp-rust` native (`voip-mlow` + `voip-relay-native`, pure Rust) tanpa `voip-libopus` / binary eksternal `gowa-voip` | Menjaga build statis `musl` (amd64/arm64) bebas dependency C `libopus`, dan 100% open-source di dalam binary `ruwa-gateway`; `WHATSAPP_VOIP_PLUGIN_PATH` tetap diterima sebagai no-op untuk kompatibilitas `.env` |
| 2026-12-14 | Kontrak REST, WS, dan Webhook dimigrasikan penuh ke GOWA `v10.2.0` (tanpa alias `/app/*` lama, `409 DEVICE_NOT_READY`, `{data, pagination}`, `device_id` + `device_jid`, hapus `session_id`) | Selaras dengan `gowa-ui v1.16.0` dan rilis GOWA v10 sebelum tag stabil `0.1.0` |
| 2026-11-24 | `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS=true` meneruskan receipt `delivery` dari semua device kontak (default: hanya device 0; `read`/`played` selalu lolos) | sama dengan GOWA `shouldForwardReceipt` |
| 2026-11-24 | Timestamp grup (`/group/info`, `/user/my/groups`, `created_at` info-from-link, `requested_at` participant-requests) pakai `chat::format_go_time` (UTC), bukan `format_ts` | di GOWA nilainya `time.Time` dari whatsmeow yang di-marshal apa adanya, dan `time.Local` dipatok UTC; `APP_TIMEZONE` hanya untuk `formatTimestamp` |
| 2026-11-24 | `APP_TRUSTED_PROXIES` meniru Fiber `TrustProxy`: `X-Forwarded-Proto`/`-Protocol`/`-Ssl`/`X-Url-Scheme` + `X-Forwarded-Host` (nilai pertama) hanya dipakai bila IP peer (`ConnectInfo`, IPv4-mapped dinormalkan) ada di daftar; dipakai `qr_link` (`/app/login`, `/devices/{id}/login`) dan `file_url` (`/message/{id}/download`, `/newsletter/messages/{id}/download`). Entri salah → gagal start | sebelumnya `qr_link` selalu percaya `X-Forwarded-*` dari siapa pun (bisa dipalsukan) dan `file_url` selalu `http://`. **Perubahan perilaku**: tanpa env ini header forwarded kini diabaikan, sama dengan GOWA default |
| 2026-11-24 | `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL` = `Dispatcher::legs`: leg device (+fallback secret/event global) dan leg global (secret, filter event, insecure-skip-verify global); URL global yang sama dengan URL device yang mengirim dibuang; bila filter device menolak event, URL itu tetap dapat sebagai target global; ignore-JID berlaku untuk keduanya | sama dengan GOWA `forwardPayloadWithWebhookConfig` |
| 2026-11-24 | `WHATSAPP_IGNORE_STATUS_MEDIA=true` = media dari `status@broadcast` tidak di-auto-download untuk webhook (payload bentuk `{url, ...}` seperti auto-download mati) | di GOWA flag ini hanya memengaruhi `handleImageMessage` (unduh gambar terpisah yang tak kita punya); webhook GOWA tetap mengunduh. Arti yang dipakai = maksud flag ("ignore downloading status media") |
| 2026-11-24 | `WHATSAPP_PROXY` diimplementasikan di sisi kita: `StreamDialer` sendiri (SOCKS5 RFC 1928/1929, HTTP/HTTPS `CONNECT`) dipasang via `TokioWebSocketTransportFactory::with_dialer`, plus `UreqHttpClient::with_agent` (ureq `socks-proxy`) untuk media/version fetch, satu klien dibagi semua bot | whatsapp-rust tak punya proxy bawaan; whatsmeow `SetProxyAddress` juga mencakup media. URL dari user (media, link preview) tetap langsung, seperti GOWA |
| 2026-11-24 | `WHATSAPP_PROXY` tak valid → **gagal start** (GOWA: log error lalu konek langsung); divalidasi di `Config::validate`, bukan `value_parser` clap | konek langsung diam-diam membocorkan trafik yang mestinya lewat proxy; clap mencetak nilai mentah (berisi password) di pesan error |
| 2026-11-24 | SOCKS5 selalu mengirim nama host (DNS di proxy), `socks5` = `socks5h`; ureq diberi `socks5h://` | perilaku Go `x/net/proxy`; DNS lokal bisa diracuni di jaringan DPI |
| 2026-11-24 | `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING=true` = webhook `message` juga untuk pesan yang dikirim lewat API (`deliver`); default `false` = perilaku GOWA | di GOWA env ini hanya ada di `.env.example`, tak dibaca kode; WhatsApp sudah meng-echo pesan dari HP (`is_from_me`), jadi satu-satunya arti yang tak mengubah default adalah pesan kiriman API |
| 2026-11-24 | `APP_TIMEZONE` global (`OnceLock`, `events::app_rfc3339`) dipakai `chat::format_ts` (chats, messages, reactions, anchor history) + timestamp newsletter; webhook, storage, jadwal tetap UTC; kosong = UTC, `Local`/nama tak dikenal → gagal start | sama dengan GOWA `config.AppLocation` + `formatTimestamp` |
| 2026-11-24 | Update gowa-ui jalan sebagai loop: cek pertama saat start; gagal → ulang 30 dtk, ×2, maks 30 mnt (dan tak melebihi interval); sukses → tiap `APP_UI_UPDATE_INTERVAL` (3h) ±10%. Log gagal memakai rantai error penuh (`{error:#}`) + URL | sebelumnya sekali coba saat start, kegagalan sesaat = tak ada dashboard sampai restart, dan pesan error tak menyebut penyebab |
| 2026-11-24 | `APP_UI_ASSET_SHA256` (tolak digest rilis/unduhan/cache yang beda; menerima awalan `sha256:`, huruf besar), `APP_UI_GITHUB_TOKEN` (bearer ke API + unduhan) | sama dengan GOWA `uiasset`; tanpa ETag kondisional (cukup bandingkan digest sebelum mengunduh) |
| 2026-11-24 | Rilis = binary statis musl (`--features bundled`: SQLite tertanam via `whatsapp-rust/sqlite-storage-bundled`) untuk amd64+arm64, dibangun **native** di runner masing-masing (`ubuntu-24.04`, `ubuntu-24.04-arm`); image multi-arch merakit binary itu lewat target Dockerfile `prebuilt` (tanpa kompilasi di bawah QEMU). `docker build .` biasa memakai target `source` (kompilasi di dalam) | build dev tanpa `bundled` menaut `libsqlite3` sistem (dicek `ldd`); QEMU untuk compile arm64 ~jam-an |
| 2026-11-24 | Tag harus sama dengan `version` di `Cargo.toml` (job `version` menolak bila beda); tag berisi `-` = pre-release (GitHub prerelease, tanpa tag `latest` di GHCR) | cegah binary berlabel salah |
| 2026-11-24 | Image: alpine + ffmpeg + tini, user uid 10001, `WORKDIR /data` (volume: `storages/` + `statics/` relatif cwd), `HEALTHCHECK` ke `/health` | path data server relatif ke cwd |
| 2026-11-24 | Server menangani SIGTERM (selain Ctrl-C) → `docker stop` menghentikan device dengan rapi | sebelumnya hanya SIGINT, PID 1 mengabaikan SIGTERM |
| 2026-11-24 | `/app/metrics` mempertahankan semua key GOWA; arti di Rust: `go_version` = versi rustc, `heap_alloc_bytes` = byte hidup dari `CountingAlloc` (global allocator di `main.rs`), `runtime_sys_bytes` = `VmSize`, `goroutines` = task tokio hidup, `gc_cycles` = 0; `session_store` selalu `sqlite`; `started_at` diinisialisasi di awal `main` | klien (gowa-ui) membaca key GOWA; Rust tak punya GC |
| 2026-11-24 | Scheduler: validasi payload memakai **jalur kirim yang sama** dengan mode "dry run" (`DRY_RUN` task-local; `must_login` mengembalikan penanda `SCHEDULE_DRY_RUN` setelah validasi lolos) | satu sumber validasi dengan kirim langsung; tanpa menduplikasi `ValidateSend*` GOWA |
| 2026-11-24 | Identitas occurrence di-pin lewat `PINNED` task-local (`message_id` + poll secret) dan `deliver` memakai `SendOptions::with_message_id` | retry/pemulihan crash tidak membuat pesan kedua (GOWA `ContextWithSendMessageID`) |
| 2026-11-24 | Media jadwal disimpan di `storages/scheduled/<id>/`, bukan `statics/media/scheduled/` | GOWA menaruhnya di folder yang disajikan publik lewat `/statics` |
| 2026-11-24 | Waktu `scheduled_sends` = unix detik (BIGINT); zona waktu IANA lewat `chrono-tz`; celah DST didorong maju (`02:30` NY → `03:30`), overlap pakai instan pertama | port `occurrenceOn` GOWA |
| 2026-11-24 | Opsi jadwal dibaca dari body yang sama oleh extractor `Payload` hanya bila body memuat `scheduled_at` | field jadwal tak pernah menggagalkan request yang tidak dijadwalkan; request tipe tak ditambah 7 field |
| 2026-11-23 | whatsapp-rust di-pin via git rev, bukan crates.io | 0.7.0 di crates.io mengaktifkan `simd` (nightly) |
| 2026-11-23 | Storage aplikasi pakai **diesel**, bukan sqlx | whatsapp-rust membawa diesel + `libsqlite3-sys` 0.40; dua versi akan bentrok `links = "sqlite3"` |
| 2026-11-23 | Hanya `src/wa/` yang import `whatsapp_rust`; modul lain lewat `crate::wa::sdk` | update rev library terlokalisasi |
| 2026-11-23 | Chatwoot, MCP, Postgres, migrasi sesi whatsmeow di luar scope v1 | fokus drop-in REST + webhook dulu |
| 2026-11-23 | Slot per device di `storages/devices/<id>/` + marker file `jid`; hanya slot bermarker yang auto-connect saat start | slot belum paired tidak boleh menyalakan QR sendiri |
| 2026-11-23 | Tanpa slot sama sekali → slot `default` dibuat otomatis | pengganti instance transient GOWA; client single-device tidak perlu `X-Device-Id` |
| 2026-11-23 | Reply memakai cache memori 2000 pesan terakhir per device (`device/recent.rs`) | GOWA mengutip dari chat storage (Fase 3); sementara cukup id → (chat, sender, teks) |
| 2026-11-23 | Logout lokal men-set flag `local_logout` agar event `LoggedOut` tidak dikirim sebagai webhook | GOWA hanya mengirim `device.logged_out` untuk logout dari sisi WhatsApp |
| 2026-11-23 | `/app/login` selalu membuat bot baru (stop → start) | sama dengan GOWA (#851: QR channel lama mengganggu sesi baru) |
| 2026-11-23 | Gagal bind body → 500 `INTERNAL_SERVER_ERROR` | perilaku GOWA (panic di `Bind().Body` → Recovery) |
| 2026-11-23 | Registry device di `storages/ruwa.db` (diesel, migrasi embedded) menggantikan marker file `jid` Fase 1 | data slot + webhook per device perlu tempat; slot Fase 1 tanpa baris registry diabaikan (belum ada user) |
| 2026-11-23 | Direktori session = `storage_key` (id bila aman, selain itu `x`+hex) | id device GOWA bebas (mis. `../a`); cegah path traversal |
| 2026-11-23 | Request body media **tanpa** `#[serde(flatten)]` | flatten membuat form/multipart gagal parse angka/bool (`duration`, `is_forwarded`) — ada test |
| 2026-11-23 | Fetch URL dari user menolak IP non-publik di tiap hop redirect | setara `newUntrustedHTTPClient` GOWA; cegah SSRF |
| 2026-11-23 | gowa-ui disajikan di `{base}/` (di balik basic auth), diunduh dari release GitHub terbaru saat start, diverifikasi digest SHA-256, cache `storages/ui/index.html` (fitur M4 ditarik maju) | sarana uji manual; sama dengan GOWA v9 (`APP_UI_*`) |
| 2026-11-23 | `/ws` = hub broadcast global (tokio `broadcast`, kapasitas 64; klien lambat diputus) | sama dengan GOWA: tidak di-scope per device; integrasi pakai webhook |
| 2026-11-23 | `compress` gambar default `true` (JSON tanpa field / multipart), video default `false` | GOWA preset `Compress = true` hanya di handler image |
| 2026-11-23 | Chat storage di `storages/ruwa.db` (migrasi `000002_chat_storage`); partisi `device_id` = JID akun (non-AD), fallback id slot | sama dengan GOWA (`deviceIDFromContext`) |
| 2026-11-23 | Waktu di chat storage disimpan unix detik (BIGINT), bukan TIMESTAMP teks GOWA | internal; konversi ke RFC3339 di layer HTTP |
| 2026-11-23 | Hanya query device-scoped yang diport (tanpa `GetChat`/`GetMessageByID` global GOWA) | AGENTS.md GOWA melarang lookup global untuk flow user |
| 2026-11-23 | Cache `device/recent.rs` dihapus; reply mengutip dari chat storage | GOWA `mergeReplyContext` |
| 2026-11-23 | `/send/message` tanpa `duration` mengirim `expiration` = timer chat tersimpan (atau 0) | GOWA `getDefaultEphemeralExpiration` (selalu set field) |
| 2026-11-23 | Tabel chatwoot/poll/scheduled belum dibuat | dibuat saat fiturnya (poll Fase 3, schedule Fase 4; chatwoot di luar scope) |
| 2026-11-23 | Tabel `contacts` sendiri (migrasi `000003`) sebagai pengganti contact store whatsmeow | whatsapp-rust tidak menyimpan kontak, hanya event `ContactUpdate`; GOWA memakai contact store untuk nama chat & sender |
| 2026-11-23 | Kebijakan nama di `usecase/names.rs` (fungsi murni) dipakai `/chats`, `/chat/*/messages`, dan `sender_display_name` webhook | satu sumber, port `ChatDisplayNameResolver` + `SenderDisplayNameResolver` |
| 2026-11-23 | Endpoint `/chat/*`: body gagal bind → 400 `BAD_REQUEST` `Invalid request body`; query tak valid → default | perilaku handler GOWA `ui/rest/chat.go` + Fiber `Query[T]` (beda dengan `/send/*`) |
| 2026-11-23 | Timestamp response chat = RFC3339 (zona `APP_TIMEZONE`, default UTC, sejak 2026-11-24); unix 0 → `0001-01-01T00:00:00Z` | GOWA `formatTimestamp` (zero time tetap UTC) |
| 2026-11-23 | `/message/*/delete` & `star`: `from_me`/author diambil dari salinan tersimpan, heuristik GOWA (id > 22 char = bukan dari saya) hanya bila tidak tersimpan | heuristik GOWA salah untuk id pendek dari klien lain; index app-state mengikuti whatsapp-rust (WA Web) |
| 2026-11-23 | Read/played receipt 1:1 tanpa `participant` | API whatsapp-rust (`sender` hanya untuk grup); whatsmeow juga mengabaikan sender di DM |
| 2026-11-23 | `/group/participants/{add,remove,promote,demote}`: error per peserta selain 403+`add_request` dilaporkan `status:"error"` (`Action failed (code N)`) | GOWA melaporkan semua itu `success` (menyesatkan); kasus 403 tetap persis GOWA |
| 2026-11-23 | `/group/*` memakai `Body`/`Payload` (gagal bind → 500) dan `GET` list peserta/request/export menolak `group_id` kosong dengan 400 `INVALID_GROUP_ID` sebelum cek login | perilaku handler GOWA `ui/rest/group.go` |
| 2026-11-23 | Peserta di body (`participants`) selalu ditempeli `@s.whatsapp.net` dan dicek `is_on_whatsapp` tanpa memedulikan `WHATSAPP_ACCOUNT_VALIDATION`; tak terdaftar → 400 `INVALID_JID` `user is not registered` | GOWA `participantToJID` |
| 2026-11-24 | `/user/my/contacts*` membaca tabel `contacts` kita (pengganti contact store whatsmeow), diurutkan per JID (GOWA: urutan map Go acak); `/user/my/privacy` selalu mengosongkan `last_seen` seperti GOWA | tabel `contacts` terisi dari `ContactUpdate` + replay kontak, jadi daftarnya bergantung backfill |
| 2026-11-24 | Nama grup placeholder (`Group <id>`) diisi antrean di `device/backfill.rs`: `fetch_metadata_batch` 20 grup/5 dtk, backoff 30 dtk ×2 (7 percobaan), `Forbidden`/`NotFound`/tanpa subjek final, rename hanya bila nama masih placeholder (`rename_chat_if`). Pemicu: `Connected`, selesai history sync, pertama kali grup terlihat di pesan | pola zapfast `pump_group_info`; burst query kena rate limit server dan grup tersangkut bernama "Group" |
| 2026-11-24 | Kontak diputar ulang dari HP sekali per link lewat `resync_app_state([CriticalUnblockLow], Snapshot)`; marker file `contacts-resynced` di direktori slot (ditulis saat `PairSuccess` karena link baru sudah menerima kontak, dihapus di `wipe_session`) | pola zapfast `contact_names`; HP hanya mengirim kontak saat berubah, jadi sesi lama tak punya kontak |
| 2026-11-24 | `/user/my/groups` = `list_participating` (id) + `fetch_metadata_batch` (chunk 200) → `GroupInfo` lengkap, 2 IQ berapa pun jumlah grup; tanpa grup → `data: null` | whatsmeow `GetJoinedGroups` mengembalikan peserta penuh; `list_participating` SDK hanya overview tanpa peserta, per-grup `fetch_metadata` = N IQ (risiko rate limit) |
| 2026-11-23 | Foto grup: validasi (tipe/ukuran ≤10MB/format) → 400 `INVALID_IMAGE_FORMAT`; diproses crop persegi tengah, ≤640px, JPEG q80; tanpa file `photo` = hapus foto | GOWA `ValidateGroupPhotoFormat` + `ProcessGroupPhoto` |
| 2026-12-16 | WAHA tahap 2: endpoint yang di GOWS 501 tetapi didukung usecase kita tetap diimplementasikan (`contacts/about|block|unblock`, `PUT /api/star`, `chats/*/messages/*/pin|unpin`, `chats/*/archive|unarchive`, tag anggota grup); yang tetap 501 seperti GOWS: `sendLinkPreview`, `send/buttons/reply`, `DELETE chats/{id}`, `DELETE chats/{id}/messages`, `DELETE groups/{id}` | fitur lebih berguna daripada kesetiaan pada keterbatasan engine; pesan 501 sama dengan GOWS |
| 2026-12-16 | WAHA: `chat.archive`, `group.join`, `group.leave` tidak dibuat | hanya WEBJS yang memancarkannya, GOWS tidak |
| 2026-12-16 | WAHA: bug GOWS tidak ditiru — `GET /presence` mengiterasi cache dengan benar (GOWS iterasi indeks array), `group.v2.join` `membersCanSendMessages = !IsAnnounce` (GOWS `!!IsAnnounce`, terbalik dari update parsialnya); `poll.vote` `poll.from|to` memakai id kita (GOWS menulis `me`) | perilaku yang dimaksud field |
| 2026-12-16 | WAHA: secret poll disimpan di tabel `waha_polls` (migrasi `000008`, cascade dari `devices`), diisi dari poll terkirim maupun diterima | storage chat GOWA tidak menyimpan `messageSecret`; dibutuhkan `decrypt_vote_raw` dan `vote_raw` |
| 2026-12-16 | WAHA: REST grup mengembalikan JSON `GroupInfo`/`GroupParticipant` whatsmeow (PascalCase) seperti GOWS, bukan snake_case GOWA; peserta di body diterima `@c.us`/`@lid` tanpa cek `is_on_whatsapp` | GOWS meneruskan JSON gows apa adanya |
| 2026-12-21 | Poll mode GOWA: definisi + `messageSecret` + creator disimpan di `poll_definitions` (migrasi `000010`, PK device+chat+id); creator = alamat mentah pengirim (bisa LID), JID PN sendiri untuk poll kita — sama dengan `waha_polls` yang sudah diuji akun nyata | whatsapp-rust tidak membuka store message secret; dekripsi vote/edit butuh secret + creator |
| 2026-12-21 | Vote/edit poll tanpa definisi tersimpan → `decrypt_failed` (bukan `definition_missing`); `definition_missing` hanya untuk vote yang terbuka tapi definisinya tak ada (tidak terjadi di ruwa) dan tambah opsi tanpa definisi | GOWA bisa mendekripsi lewat store whatsmeow walau definisi hilang; kita hanya punya secret dari tabel sendiri |
| 2026-12-21 | Labels mode GOWA dibaca dari proyeksi label persisten SDK (`client.labels().view_all()`, rebuild sekali bila belum pernah sinkron), bukan tabel `labels`/`chat_labels` seperti GOWA; tulis lewat `guard()` (`write_label`, `delete_label`, `apply_chat_labels` — lepas label menghapus bentuk PN dan LID dalam satu patch). Tanpa client (slot belum pernah login) daftar label kosong dan filter `label_id` tidak cocok apa pun | SDK sudah menyimpan label + keanggotaan dari app-state (dipakai WAHA, teruji akun nyata); tabel kedua hanya menambah sinkronisasi ganda |
| 2026-12-21 | `WHATSAPP_WEBHOOK_INCLUDE_RAW`: `raw.message` = protojson dari `prost-reflect` `DynamicMessage` (decode ulang bytes pesan SDK dengan descriptor `src/wa/whatsapp.desc` yang di-vendor dari `waproto/src/whatsapp.desc` rev SDK; `skip_default_fields`, bytes base64, int64 string, enum nama); `raw.info` dibangun manual dengan 23 field `types.MessageInfo` whatsmeow (nilai nol Go untuk field yang tidak ada di SDK, `VerifiedName.Certificate` selalu `null`) | serde waproto bukan protojson; opsi (a) dipilih user. **Saat bump rev SDK, salin ulang `whatsapp.desc`** |

## Catatan / jebakan

- **Mode WAHA** (`src/waha/`): status sesi dari observer (`Started`→STARTING, QR→SCAN_QR_CODE, `Connected`→WORKING, `Disconnected`→STARTING, `LoggedOut`/`TemporaryBan`/`StreamReplaced`/`ClientOutdated`/`ConnectFailure`/QR habis→FAILED dengan `data.reason`; `Stopped`→STOPPED kecuali sedang FAILED). Endpoint kirim menunggu WORKING sampai 10 s lalu 422 seperti WAHA. `GET /api/sessions` tanpa `all` hanya sesi yang berjalan. Belum didukung: `linkPreview` (teks dikirim tanpa preview), `asNote` video, `id` kustom di `sendText`, passkey, `config.client.deviceName` per sesi (pakai `WAHA_CLIENT_DEVICE_NAME` global), `config.noweb|gows|webjs`. Dedup seperti WAHA (`DistinctAck` kunci `id-ack-participant`, `DistinctMessages` kunci `fromMe_id`, reset 60 s) per sesi. **LID**: chat pribadi yang dialamatkan WhatsApp lewat LID datang sebagai `from: "…@lid"` (sama dengan GOWS yang memakai `Info.Chat` apa adanya; nomor HP ada di `_data.Info.SenderAlt`), sehingga id di `message.ack` (`true_…@lid_ID`) bisa beda chat dengan id respons `sendText` (`true_…@c.us_ID`) — cocokkan lewat bagian ID. Receipt datang per perangkat (termasuk `:99@hosted.lid`), di-normalisasi ke `@lid` lalu di-dedup. `reaction.messageId` ditulis dari sisi kita (beda dari GOWS yang memakai key apa adanya): di chat pribadi key yang menunjuk JID/LID kita dibalik, di grup key dengan `participant` = JID/LID kita jadi `fromMe: true` + nomor kita, sehingga id sama dengan respons kirim. `sendText` memakai usecase GOWA, jadi timer pesan sementara chat ikut terpasang. Validator skema mini di `src/waha/contract_tests.rs`: spec WAHA menandai beberapa enum string sebagai `type: object`, jadi `enum` diperlakukan lebih dulu.

- `WHATSAPP_PROXY` (`src/wa/proxy.rs`): skema `socks5`/`socks5h`/`http`/`https`, port default 1080/80/443, `user:pass@` di-percent-decode
  (SOCKS5 maks 255 byte). Log & `Debug` hanya menampilkan `skema://***@host:port`. Yang lewat proxy: WebSocket WhatsApp +
  semua HTTP SDK (upload/unduh media, version fetch). Yang **tidak**: unduh URL dari request user, link preview, update gowa-ui,
  webhook (sama dengan GOWA untuk dua yang pertama). Proxy HTTPS: TLS ke proxy memakai `default_tls_connector` SDK
  (webpki roots), lalu TLS kedua ke WhatsApp di dalam tunnel. Upload media lewat proxy belum diuji dengan akun.
- `APP_TRUSTED_PROXIES`: `.env.example` GOWA berisi `0.0.0.0/0` (percaya semua peer IPv4, bukan IPv6). Router di-serve dengan
  `into_make_service_with_connect_info::<SocketAddr>()`; test in-process (`oneshot`) tak punya `ConnectInfo` → tak pernah
  dipercaya. Server kita tak melayani TLS sendiri, jadi skema tanpa proxy tepercaya selalu `http`.
- `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL`: tiap leg ditandatangani dengan secret-nya sendiri (body sama). Leg dikirim paralel per URL
  (tiap URL di task sendiri, seperti sebelumnya), jadi satu URL lambat tak menahan yang lain.
- `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`: dikirim dari `usecase::send::deliver` (semua `/send/*`, forward, jadwal) setelah ack
  server & simpan; nack tidak dikirim. Tidak mencakup reaction/revoke/edit/auto-reply (tak lewat `deliver`). Job `Sent` masuk
  antrean processor yang sama, payload dari `events::message_payload` (sama persis dengan pesan `is_from_me` dari HP; ada test).
  Media kiriman API ikut auto-download (diunduh ulang dari CDN) bila `WHATSAPP_AUTO_DOWNLOAD_MEDIA` aktif. Karena job baru
  diantrekan setelah ack (≤5 dtk), receipt `message.ack` bisa saja tiba sebelum webhook `message`-nya.

- `/app/metrics` (`src/sysmetrics.rs`): folder `media` (= `statics/media`) dan `storages` dijalankan walk di `spawn_blocking` dan di-cache 1 menit **tanpa memedulikan** daftar folder (seperti GOWA); symlink dihitung ukuran dirinya, tak diikuti. Nilai `null` bila tak tersedia (non-Linux, limit cgroup `max`). Envelope kita tak punya field `status` (hanya `code`/`message`/`results`, sama untuk semua endpoint). Clippy `unnecessary_cast` di `statvfs` di-allow demi portabilitas tipe.
- CI memakai toolchain `1.97` (sama dengan `rust:1.97-alpine`); naikkan keduanya bersamaan. CI memakai `clippy -D warnings`. Job `musl-build` di CI membangun profil rilis agar kerusakan musl ketahuan di PR. Build Docker dari nol ~12 menit.
- `ubuntu-24.04-arm` gratis hanya untuk repo publik; repo privat butuh runner arm berbayar atau ganti ke QEMU.
- Scheduler (`usecase/schedule.rs`, `schedule_time.rs`, `schedule_dispatch.rs`, `storage/schedule.rs`): worker tiap 5 dtk (`Worker<Backend>`; `DeviceBackend` untuk produksi, backend palsu untuk test) — pulihkan lease kedaluwarsa (120 dtk; occurrence yang sudah di-pin dikenai 1 percobaan), lalu klaim satu per satu job `active` yang jatuh tempo. Percobaan maks 10; retry `15 dtk · 2^percobaan` (tanpa kenaikan, jadi 15, 30, 60 … maks 5 mnt); device offline → coba lagi 30 dtk **tanpa** biaya percobaan; validasi/payload rusak → `failed` langsung; kehabisan percobaan → job berulang **melewati** occurrence itu (slot berikut, jatah baru), job sekali jalan `failed`; `end_at` lewat → `completed` tanpa kirim. `resume`: job sekali jalan yang terlambat dikirim segera, job berulang lanjut di slot berikut (id pin lama dibuang) atau `completed`. Beda dari GOWA: kolom `legacy_attempt_unknown` tidak ada (tak ada baris lama); `/send/chat-presence` dengan field jadwal → 400 `chat presence cannot be scheduled`; `send/presence` tak dijadwalkan. `deliver` kini menunggu ack ≤5 dtk (lihat catatan nack) sehingga satu occurrence bisa lebih lama — masih jauh di bawah batas 120 dtk. Hapus device (`DELETE /devices/{id}`) menghapus jadwal & medianya; media yatim dibersihkan saat start. `phone` jadwal tersimpan seperti GOWA setelah `sanitize_phone` (`+62…@s.whatsapp.net`).
- Forward terjadwal: `ForwardRequest` kini membawa `message_id` (diisi dari path, menimpa body) agar payload tersimpan mandiri; `validate_scheduled_forward` (wajib `message_id`/`phone`, nomor, `duration`, pesan ada di storage device → kalau tidak **400** `message with ID X not found`, bukan 500 seperti forward langsung; tipe tak didukung → 400) dijalankan saat membuat **dan** saat jatuh tempo (sumber terhapus → `failed` permanen). Cek jadwal (`timezone`, dst.) dijalankan sebelum cek storage. Summary `Forwarded message`.
- Belum di scheduler: wake-up segera saat job baru jatuh tempo (worker polling 5 dtk), metrik.
- `cargo test`/`clippy` penuh bisa gagal `ld … signal 9` (kehabisan memori); pakai `-j 1`. Kompilasi ulang `-j 1` ~4–8 menit — jalankan di latar belakang.
- Newsletter live-updates (`device/live_updates.rs`): langganan di memori per device (hilang saat restart), diperpanjang di 80% durasi grant (min 5 dtk), gagal → backoff 30s×2 maks 5m dan tak melewati kedaluwarsa; `Connected` memicu renew semua; logout/hapus device (`wipe_session`) menghentikan semua; akun slot berganti → langganan dihapus. `GET` selalu array terurut; `DELETE` tanpa langganan → 400 `no live updates subscription for …`. Beda dari GOWA: tak ada penanda "pending" saat subscribe bersamaan unsubscribe. Event `newsletter.message`: hanya counter (`server_id`, `forwards_count>0`, `reaction_counts`); `views_count`/`message_id`/`type`/`timestamp` tak ada di event SDK; timestamp = waktu proses. Event `newsletter.joined|left|mute` dibaca dari `Event::MexNotification` (`data.xwa2_notify_newsletter_on_join|leave|mute_change`), sama dengan whatsmeow. Server kini melaporkan bisukan sebagai `on_user_setting_change` (`setting.type` = `MUTE_ADMIN_ACTIVITY`), yang tidak dikenal GOWA v10.8.0; ruwa membaca keduanya; notifikasi mex lain diabaikan.
- Newsletter: `follow`/`unfollow` = `newsletter().join/leave`; `info` lewat id atau `invite` (awalan `https://whatsapp.com/channel/` dibuang); `messages` = `get_messages(count, before)`; `download` mengambil 1 pesan (`before = server_id+1`) lalu `client.download` — media saluran tanpa `media_key` (plaintext) terunduh benar (uji live 2026-12-17). `file_url` selalu ada (path `statics/...`). Validasi: `newsletter_id` wajib + harus berakhiran `@newsletter` (unfollow hanya wajib), `count` 1–100 (default 25), `before` ≥ 0, int query tak valid → 400. `message-updates` = IQ `newsletter` ke JID channel dan `directory` = query GraphQL WA Web, keduanya di `src/wa/channel_query.rs` karena SDK tak punya pembungkusnya. `message-updates` tanpa `after` tidak pernah dijawab server, jadi wajib. Halaman yang tidak konsisten (id di luar batas, ganda, cursor tidak maju) → 500, sama dengan GOWA. Channel yang tak diikuti ditolak server bila data viewer diminta (405); `info` lalu mengulang sebagai tamu (`channel_query::info_as_guest`), sama dengan GOWA. `/send/image|file|video|audio|sticker` dan re-upload forward ke saluran memakai upload plaintext + `media_id` (lihat keputusan 2026-12-17), sudah diuji live. **Batasan WhatsApp**: saluran hanya menampilkan teks, gambar, video, stiker, polling, dan voice note; dokumen dan audio non-PTT diterima server tetapi di HP tampil "your version of WhatsApp doesn't support it" (sama di GOWA, yang juga tidak memvalidasi). ruwa mengikuti GOWA: tidak ditolak.
- Nack kirim (463 dst.): whatsapp-rust kembali dari `send` sebelum server menjawab; jawabannya datang sebagai `Event::ServerAck` (`class=message`, `error=Some(code)`). `device/acks.rs` (`AckBook`, 512 id terakhir per device) menyimpannya dan `usecase::send::deliver` menunggu verdict id-nya **maks 5 dtk** (whatsmeow menunggu ack penuh): `463` → 429 `WA_REACHOUT_TIMELOCK` (teks GOWA), kode lain → 500 `server returned error N`; nack → pesan **tidak** disimpan. Tanpa ack dalam 5 dtk → dianggap sukses. Efek samping: tiap kirim kini menunggu ack (biasanya ratusan ms). Ack juga membawa timestamp server (belum dipakai untuk `status` kirim — gap lama).
- `device.reachout_timelock`: `ends_at` dari `time_enforcement_ends` (detik unix, string), dikirim juga ke WS `DEVICE_REACHOUT_TIMELOCK`.
- Label: `label.edit` dari `LabelEditUpdate`, `label.association` dari `LabelAssociationUpdate` (hanya level chat; per-pesan `MessageLabelAssociationUpdate` sengaja tak diteruskan, sama dengan GOWA). Hanya field yang dikirim WhatsApp yang muncul. `predefined_id` dikirim sebagai **angka** (int32, perilaku kode GOWA) walau contoh dokumen menulis string `"1"`. `timestamp` = `action_timestamp` bila ada, selain itu waktu proses.
- `message.deleted` (dari `DeleteMessageForMeUpdate`): seperti GOWA, hanya dikirim bila salinan pesan ada di storage device itu (dicari per id, lalu baris dihapus); tanpa `timestamp` top-level (ada di payload, = waktu proses). `from` = peserta bila disebut, selain itu akun sendiri bila `from_me`, selain itu chat (SDK tak punya `SenderJID` whatsmeow persis). `chat_id` = chat tersimpan, `chat_lid` bila event menyebut chat dengan LID.
- Presence sendiri (`device/presence.rs`): saat `Connected` dikirim `WHATSAPP_PRESENCE_ON_CONNECT` (`available`/`unavailable`/`none`, default `unavailable`, nilai lain = unavailable seperti GOWA). Pulse (default aktif): tiap menit tiap device yang connected & login dicek; bila ≥ `WHATSAPP_PRESENCE_PULSE_INTERVAL` (24h) sejak pulse sukses terakhir → available, tidur `..._DURATION` (5m), lalu unavailable. Pulse gagal dicoba lagi pada cek berikutnya. Durasi memakai subset `time.ParseDuration` Go (`h m s ms`, bisa digabung); nilai 0/negatif **ditolak** saat start (GOWA diam-diam memakai default). Efek samping (dari dokumen GOWA): akun *available* menekan notifikasi di HP — makanya default `unavailable`. Pulse jalan per proses, state `last` hanya di memori (restart → pulse langsung).
- Event `presence`: `timestamp` = waktu proses (GOWA `time.Now()`), `last_seen` hanya bila SDK memberi nilai. WhatsApp hanya mengirimnya untuk kontak yang sudah di-subscribe (`/user/presence/subscribe`) dan selama akun berstatus *available*; dengan default `WHATSAPP_PRESENCE_ON_CONNECT=unavailable` akun hanya *available* saat pulse (5 mnt per 24 jam), jadi event jarang muncul — set `available` bila butuh presence (lihat catatan presence sendiri di atas).
- Auto reply/mark read ada di `device/processor.rs` (`auto_reply`, `auto_mark_read`), dijalankan setelah pesan masuk disimpan dan sebelum webhook (urutan GOWA). Auto-reply hanya untuk chat 1:1 (`@s.whatsapp.net`/`@lid`), teks ketikan asli (bukan caption; edit teks dihitung), bukan pesan sendiri; balasan dikirim ke `sender` dan disimpan ke chat storage. Mark read memakai waktu sekarang dan, di grup, menyebut pengirim. Balasan otomatis tidak memakai chat-presence/jeda apa pun; tidak ada pencegahan loop selain filter di atas (dua akun dengan auto-reply saling membalas bisa berputar — GOWA sama).
- Call: `call.offer` hanya dari `CallAction::Offer` (`MissedCall` dari offline queue tidak dikirim; GOWA/whatsmeow juga hanya `CallOffer`). `from` = `call_creator`; auto-reject memakai `voip().reject_call(call_id, from, creator)` dengan timeout 10 dtk, gagal → `auto_rejected:false`. `/call/reject` memakai caller_jid sebagai `peer` dan `creator` (SDK memisahkan keduanya untuk companion-device). Panggilan masuk belum disimpan sebagai baris `media_type = call`.
- `/user/business-profile`: jam buka `HH:MM` dihitung dari **menit** sejak tengah malam (540 → `09:00`); GOWA membagi 100 (`FormatBusinessHourTime`) sehingga 540 jadi `05:40` — kami sengaja tidak meniru bug itu. Waktu kosong → `00:00` (nilai nol Go). `profile_options` berisi `description`/`website` (SDK tak mengekspos flag commerce whatsmeow), `null` bila kosong. Bukan akun bisnis → 500 `business profile not found`.
- `/user/my/newsletters`: JSON meniru skema `Newsletter` OpenAPI; field yang tak diekspos SDK (`name.id`, `update_time`, `picture.id/direct_path`, `reaction_codes`) berupa string kosong. Jumlah pelanggan kosong diisi `get_metadata` per saluran (batch 5, timeout 5 dtk; GOWA sliding window). Tanpa saluran → `data: null`.
- Poll: pesan dibangun sendiri (SDK `polls().create` tak bisa menambah `expiration`): v3 bila `max_answer == 1`, v1 selain itu, `message_secret` 32 byte acak, dikirim lewat `deliver`. Belum: tabel `poll_definitions` (GOWA menyimpannya untuk meresolusi vote) dan event/endpoint vote; batas SDK (2–12 opsi) tidak divalidasi di sisi kita — server yang menolak.
- Sticker: WebP animasi dikenali dari header (VP8X flag, tanpa `webpmux`) → wajib 512x512 & <500KB, dikirim apa adanya; selain itu didecode (GIF = frame pertama), dipas ke 512x512, dikonversi WebP lossy q60 lewat ffmpeg (GOWA sama), atau **lossless** lewat crate `image` bila ffmpeg tak ada (file lebih besar; GOWA gagal 500 tanpa ffmpeg/cwebp). WebP animasi invalid-dimensi → 400. `/send/presence` dengan `type` kosong → 400 (GOWA lolos validasi lalu gagal di whatsmeow). Chat-presence tidak ada media (`composing`/`paused` saja).
- Event grup: `Add` → `group.participants` join (+ `group.joined` bila akun sendiri ada di daftar), `Remove` → leave, `Promote`/`Demote`; `Subject` → `group.info` + nama chat tersimpan diganti (`rename_chat`, hanya bila chat sudah ada). Belum: `Create` (raw node) tidak memicu `group.joined`; `reason` hanya `invite`/kosong (whatsmeow punya jenis lain); `Modify`, description, locked/announce tidak dikirim (GOWA juga tidak). `group.joined` dikirim berdampingan dengan `group.participants` untuk akun sendiri — belum dicek apakah whatsmeow melakukan hal sama.
- Carousel `/send/interactive`: pakai kartu seragam (semua bergambar, jenis tombol sama). Campuran kartu bergambar + `quick_reply` dan tanpa gambar + `cta_url` tampil "your version of WhatsApp doesn't support it" di Android; belum dipisahkan mana dari dua beda itu yang jadi penyebab. API tidak menolaknya, sama dengan GOWA.
- `target/` bisa mencapai puluhan GB. Di mesin dev ini `target` = symlink ke `/data/fadlee/cargo-target/ruwa-gateway`; jangan pakai `cargo clean` di sana tanpa mengecek symlink-nya masih ada sesudahnya.
- Cold build pertama ~4,5 menit (whatsapp-rust besar). Clippy cold ~2 menit.
- Server menolak start bila `APP_BASIC_AUTH` kosong dan host bukan loopback (perilaku GOWA).
  Untuk dev lokal pakai `APP_HOST=127.0.0.1`.
- Server menulis ke `storages/` dan `statics/` **relatif terhadap cwd**. Untuk eksperimen jalankan dari
  direktori lain (di-gitignore, tapi tetap rapi).
- Perbedaan perilaku dari GOWA yang disadari (belum ditutup):
  - Tabel `contacts` hanya terisi dari `ContactUpdate` (app state), push name pesan/history, dan verified name —
    whatsmeow juga mengisi dari sumber lain (mis. `contacts` history sync, usync). Nama bisa lebih jarang terisi.
  - Nama chat 1:1 dari history sync memakai `displayName` percakapan saat ingest; GOWA lebih dulu tanya contact store
    (di read path, `/chats` tetap memakai contact store bila nama tersimpan berupa nomor/JID).
  - Pesan error parse `start_time`/`end_time` meniru format Go tetapi detail error-nya dari chrono.
  - Webhook `message` belum membawa `media_info`, `conversion`, `referral`, `forwarding_score`, `mentioned_jids`, `expiration`, `album`/`album_id`, dan `interactive_media` (media header/kartu interactive) — GOWA ya.
  - Panggilan masuk belum disimpan sebagai baris `media_type = call` (`CreateIncomingCallRecord`) → bersama `call.offer`.
  - History sync tidak ditulis ke file JSON `storages/history-*.json` seperti GOWA (hanya ke DB).
  - Media kedaluwarsa (403/404/410) tidak diminta ulang dari HP (`ExpiredMediaRecovery`, `UpdateMessageMedia`) —
    download/forward re-upload gagal dengan pesan error biasa.
  - `/message/*/download`: `file_url` selalu `http://<Host>`; GOWA memakai skema Fiber (https bila TLS/proxy tepercaya).
  - `allow_reshare` divalidasi tapi flag reshare belum dipasang ke pesan status.
  - Status message `/send/message` memakai waktu lokal server (UTC), bukan timestamp ack server.
  - `qr_duration` = setengah timeout QR dari whatsapp-rust (hasil live: 29), GOWA/whatsmeow biasanya 30.
  - Link preview: hanya `jpegThumbnail` inline; GOWA juga meng-upload thumbnail resolusi tinggi (`MediaLinkThumbnail`).
  - Kirim media ke newsletter: upload plaintext + `media_id` sejak 2026-12-17 (sebelumnya upload terenkripsi biasa).
  - Thumbnail dokumen hanya untuk file gambar (GOWA juga PDF).
  - `/user/info`: `name` kosong (butuh chat storage); daftar device dari usync device list.
  - `/group/info` & `/user/my/groups`: JSON = `whatsmeow types.GroupInfo` dari `parseGroupNode` di whatsmeow `307a2edf117d`
    (pin GOWA), 32 key urut struct Go (`zero_group_info`). Waktu selalu UTC (GOWA `time.Local = time.UTC`), bukan `APP_TIMEZONE`;
    `ParticipantCount` = atribut `size` (0 bila tak ada), `Participants` kosong = `null`, `DisplayName` = atribut `display_name`
    server (bukan nama kontak), `TopicDeleted` selalu `false` (whatsmeow juga tak mengisinya). Beda: `PhoneNumber` peserta LID
    juga diisi dari pemetaan LID→PN SDK bila node tak membawa `phone_number`. Grup `Truncated` = struct nol + identitas/hierarki/jumlah.
  - `/group/participants|participant-requests`: `display_name` hanya dari tabel `contacts` (GOWA juga memakai verified name dari usync).
  - `/user/avatar` GET: SDK memberi `NotFound`/`NotAuthorized` (bukan error) → `AVATAR_NOT_SET` 404 / `AVATAR_HIDDEN` 403 dengan pesan whatsmeow; timeout 5 dtk per percobaan → 408 `CONTEXT_ERROR`; `is_community` dipaksa false untuk JID user dan, bila gagal, jatuh ke rute biasa (hanya diklasifikasi bila kedua percobaan sepakat, selain itu 500). Boolean query tak valid → 500 (Fiber `Bind().Query`). `type` = `preview`/`image` menurut `is_preview` (GOWA: atribut node). POST: tanpa file → 500 sebelum cek login; foto diproses seperti foto grup (crop persegi, ≤640px, JPEG q80) lalu `profile().set_profile_picture`.
  - `/user/presence/subscribe`: LID yang pemetaannya diketahui diubah ke nomor oleh `resolve_recipient` (GOWA menolaknya sebagai non-user); log peringatan GOWA (subscribe saat `WHATSAPP_PRESENCE_ON_CONNECT` ≠ `available`, `usecase/user.go`) belum ditiru.
  - `/user/pushname`: nama kosong ditolak whatsapp-rust → 500 (GOWA mengirim app-state kosong tanpa validasi); `SyncPending` (presence terkirim tapi app-state gagal) dipetakan ke 500 seperti GOWA. `/user/pushname` memakai scope device (GOWA memakai `c.Context()` tanpa device).
  - `/user/my/contacts/detailed`: `lid` dari `get_lid_pn_entry` (PN→LID) — hanya terisi bila pemetaan sudah dipelajari SDK; filter bot memakai prefix `1313555`/`131655500` (whatsmeow `IsBot`).
  - `/user/my/groups`: grup yang daftar pesertanya dipotong server (`Truncated`) keluar dengan `Participants: []` + `ParticipantCount` benar dan field lain kosong; grup `Forbidden`/`NotFound` di antara dua IQ dilewati. `ParticipantCount` kini juga ada di `/group/info` (struct Go sama). `truncated_group_json` belum punya unit test (`GroupOverview` `non_exhaustive`, tak bisa dibangun di luar SDK).
  - `/group/info-from-link`: `participant_count` = jumlah peserta di respons (atau atribut `size` bila daftar kosong).
  - `/group/join-with-link` pada grup yang butuh persetujuan tetap mengembalikan `group_id` (GOWA/whatsmeow sama), tanpa penanda "pending".
  - `/group/topic` memakai `PreviousDescription::Resolve` (satu IQ tambahan untuk membaca id deskripsi sebelumnya).
  - Env GOWA yang belum didukung (di luar Chatwoot/MCP/Postgres):
    `WHATSAPP_CHAT_STORAGE`, batas ukuran via env (`WHATSAPP_SETTING_MAX_*`; konstanta default GOWA dipakai).
- **WAHA tahap 2**: riwayat (`chats/*/messages`, `overview`, `GET /api/messages`) dibaca dari storage chat GOWA (tak ada proto penuh): `body` = konten tersimpan, `location|vCards` null, `replyTo` hanya id + author, `source` selalu `app`; `ack` pesan sendiri = receipt terakhir yang sempat terlihat (cache per sesi 7 hari) selain itu `SERVER`, pesan masuk `DEVICE`; `filter.ack` disaring di memori; urutan `asc` membaca semua baris lalu membalik. Chat `@lid` juga dicari di kunci PN. `poll.vote` di DM: `vote.to` null seperti GOWS (melanggar skema `PollVote`). Suara hanya bisa dibuka untuk poll yang terlihat setelah fitur ini aktif (secret tersimpan); sisanya `poll.vote.failed`. `invite-code` mengembalikan string polos (text/html) seperti NestJS. `GET groups` memakai `list_participating` + `fetch_metadata_batch` (grup terpotong → `GroupInfo` minimal). Presence cache TTL 1 jam, foto profil 24 jam.
- **WAHA join-request**: permintaan lewat link datang sebagai `<created_membership_requests request_method="invite_link"/>` **tanpa** anak `<requested_user>`; peminta = atribut notifikasi `participant`/`participant_pn` (SDK hanya membaca anak → `requests` kosong), jadi `groups::derived` jatuh ke penulis notifikasi. `<revoked_membership_requests>` membawa `<participant jid phone_number>` tetapi SDK hanya memberi `Vec<Jid>`: `requesterPn` terisi untuk `revoked` (dari `participant_pn`), `null` untuk `rejected` (GOWS mengisinya). Nomor yang dikeluarkan admin tidak bisa join lewat link ("you were removed") sampai ditambahkan lagi; yang keluar sendiri bisa. Media riwayat lama (>~beberapa minggu) ditolak CDN 403 → `media.error` terisi, `url` null (tak ada media retry ke pengirim). Timestamp payload `group.v2.*` milidetik (GOWS `Date.now()`, walau contoh openapi detik), kecuali `participants.tag` detik (GOWS `parseTimestampToSeconds`).
- **WAHA presence**: seperti WAHA/GOWS, event typing/online hanya datang setelah sesi online (`POST /api/{session}/presence {"presence":"online"}`) dan berlangganan (`/presence/{chatId}/subscribe`); saat terhubung presence sendiri diset unavailable (default GOWA). Tag anggota grup (`participants/v2/tags*`) tidak ada di metadata server: disimpan per sesi di memori dari event `group.v2.participants.tag` dan `PUT tags/my` (hilang saat restart). `poll.vote` untuk suara yang kita kirim lewat API tidak muncul (tidak di-echo, sama dengan GOWS).
- Header signature webhook GOWA: `X-Hub-Signature-256: sha256=<hex>`; body JSON key tersortir (Go map).
- Event `message` tidak punya `timestamp` top-level; `message.ack` dan `device.*` punya.
- Fitur `legacy-session-interop` di whatsapp-rust kandidat untuk migrasi sesi whatsmeow (Fase 5 spike).
- Source referensi lokal (via `opensrc`):
  - GOWA: `~/.opensrc/repos/github.com/aldinokemal/go-whatsapp-web-multidevice/main`
  - whatsapp-rust (rev yang di-pin): `~/.cargo/git/checkouts/whatsapp-rust-*/94877be`
  - zapfast (pola multi-akun): `~/.opensrc/repos/github.com/crmne/zapfast/main`

- **WAHA tahap 3**: label dibaca dari proyeksi app-state SDK (`labels().view_all()`, dibangun ulang sekali bila `Uninitialized`), termasuk list bawaan (Unread/Favorites/Groups, `type` 1/2/3); batas 20 label hanya menghitung `type` none/0/5. Keanggotaan chat bisa tersimpan di bawah PN atau LID → `labels/chats/{id}` mencocokkan keduanya; penambahan memakai bentuk id yang diminta (seperti GOWS). Event `label.*` tidak dikirim saat full sync. LID: `/lids` = `get_all_lid_mappings` backend SDK (diurut `lid`, `limit` default 100, `0` = semua). Channel preview memakai `get_messages(jid)` setelah resolve invite (GOWS memakai pesan-by-invite); `viewCount` biasanya `null` untuk follower. Event: WhatsApp mobile diam-diam membuang `eventMessage` tanpa `isCanceled` (ter-ack DEVICE tapi tak tampil). Status pesan sendiri tidak masuk chat storage dan tidak memicu `message.any`. `linkPreview` / `canBeReshared` status diabaikan.

- **WAHA tahap 4**: `server/stop` mengirim SIGTERM (graceful, keluar paksa 10 dtk kemudian) atau SIGKILL (`force`) ke proses sendiri setelah 1 dtk; di build test tidak melakukan apa-apa. Flag autostart sesi tidak diubah, jadi supervisor (Docker) yang menyalakan ulang akan memulihkan sesi. `server/environment` menampilkan nilai env apa adanya, termasuk `WAHA_API_KEY` (sama dengan WAHA; butuh API key). `config.proxy.scheme` sesi kini dihormati (sebelumnya selalu `http`). Probe `connect` tidak memakai kredensial; `http|exit-ip` mengambil maksimal 16 KB body. Rute `media/convert/*` memakai `WorkingSessionParam` → sesi tak ada = 422 (bukan 404). `timeEnforcementEnds` `0` dari SDK → `null` (GOWS `omitzero`). Perubahan capping (termasuk ke `NONE`) menerbitkan ulang WORKING, sama dengan `MessageCappingTracker`.

## Log

### 2026-12-26 — Penandatanganan APK Android dengan kunci tetap
- `android/app/build.gradle.kts`: `signingConfigs.release` dari env `ANDROID_KEYSTORE_FILE` + `ANDROID_KEYSTORE_PASSWORD` (PKCS#12, alias `ruwa`); tanpa env, build debug tetap jalan dan build release tidak ditandatangani. `android/create-keystore.sh` membuat kunci (hanya butuh `openssl`, menolak menimpa file).
- Workflow "Android APK": `assembleRelease`, cek secret, `apksigner verify --print-certs`. Artifact kini `ruwa-gateway-android-apk` berisi `app-release.apk`.
- Diuji lokal di Docker (kunci percobaan, `libruwa.so` tiruan): APK bertanda tangan, sidik jari cocok; build tanpa kunci juga lulus; `actionlint` hanya saran gaya. Belum: workflow di GitHub dengan kunci asli dan pemasangan di HP.
- Pengguna APK sampai `v0.3.0` harus hapus-pasang satu kali terakhir; sebut di catatan rilis berikutnya.

### 2026-12-25 — Build macOS rilis dalam satu job
- `release.yml`: job `macos` menggantikan `darwin_amd64` + `darwin_arm64`; `docker` dan `release` tetap menunggu semua build. Paket diperiksa sebelum diunggah: arsitektur lewat `lipo -archs`, dan versi dengan menjalankan binary arm64. Artifact workflow kini `binary-darwin` (berisi dua zip); isi halaman rilis tidak berubah.
- Skrip pengemasan disimulasikan lokal (normal, arsitektur salah, versi salah) dan lolos `actionlint` (hanya saran gaya).
- Latihan `workflow_dispatch` dari branch: semua platform + image Docker lulus sekali jalan; kedua zip macOS diperiksa dari unduhan. Job macOS 28 menit **tanpa cache** (dua job lama 8–10 menit dengan cache). Cache hanya terbaca oleh tag bila dibuat di `main`, jadi jalankan latihan di `main` sebelum memasang tag.

### 2026-12-25 — Rilis `v0.3.0`
- Naik minor: kontrak GOWA `v10.8.0` (Blast, interactive, send pacing, labels, poll, channel, webhook lengkap), pencarian channel WAHA, SDK v0.9.0+. Perubahan perilaku: flag `--account-validation` dan `--webhook-retry-delay` ditolak, `order.title`, `group.info` dengan `changes`, forward media tepat sekali, migrasi DB satu arah (cadangkan `storages/` dulu).
- Sebelum tag: CI `main`, CI upstream SDK `a69d3e2a`, dan workflow Release lewat `workflow_dispatch` (latihan tanpa menerbitkan) harus lulus. `versionCode` Android wajib naik tiap rilis (kini `2`); APK debug dibuat terpisah lewat workflow "Android APK" dengan `binary_run_id` = run Release, lalu diunggah ke rilis.
- Terbit: 9 binary + `checksums.txt` + APK debug, image `ghcr.io/fadlee/ruwa-gateway:0.3.0` = `latest` (amd64, arm64, arm/v7). Diuji dari unduhan: checksum, binary Linux, upgrade folder data `v0.2.1` → `v0.3.0` (tanpa akun login), image Docker.
- Latihan build dua kali batal karena antrean runner macOS arm64 (15 menit tanpa mesin), berhasil di percobaan ketiga.
- APK debug ditandatangani kunci sementara runner, jadi tidak bisa menimpa versi sebelumnya (harus hapus aplikasi, data hilang).
- Workflow "Android APK" lewat API butuh body JSON: `echo '{"ref":"vX.Y.Z","inputs":{"binary_run_id":"…"}}' | gh api -X POST …/android-apk.yml/dispatches --input -`.

### 2026-12-25 — Sisa uji akun nyata (SDK `a69d3e2a`)
Akun utama, grup `Tes ruwa tahap 2` (hanya akun utama + HP B). Semuanya **lulus**:
- **Send pacing**: kiriman terakhir dalam jatah 200, berikutnya `429 SEND_PACING_LIMITED` + `Retry-After` + `results.retry_after`; tetap ditolak setelah restart; jadwal saat jatah habis tetap `active`, `attempts` 0, `next_run_at` tengah malam UTC. Jatah kontak baru belum diuji.
- **Interactive ke grup**: dua `quick_reply`; balasan HP B masuk dengan `interactive_reply` + `selection` + kutipan.
- **Poll buatan HP B** di grup: webhook `creation` dan `vote` (`resolved`, creator LID).
- **Channel**: `POST /newsletter/create` → info, daftar, webhook `newsletter.joined`; dihapus lewat WAHA `DELETE /channels/{id}` (GOWA tidak punya endpoint hapus).
- **Aksi channel dari HP**: ikuti, bisukan, bunyikan, berhenti → `newsletter.joined`, `newsletter.mute` on/off, `newsletter.left`.
- **Hapus chat** grup: hilang dari `/chats` dan storage, chat lain utuh, tetap anggota grup.
- Sisa uji lama di akun utama dibersihkan: label `ruwa-uji-2` dihapus, chat sendiri dan channel Motekar dibunyikan lagi.

### 2026-12-25 — SDK naik ke `a69d3e2a`
- Empat commit upstream setelah `6ccf02b1`: kirim ulang pesan grup memakai data grup lokal dan menahan kiriman bila keanggotaan tidak pasti (#2467, #2510), kompatibilitas `Runtime` (#2509), baca penugasan chat bisnis tanpa client (#2511, tidak dipakai). ruwa tidak perlu diubah; tanpa migrasi DB; `whatsapp.desc` sama.
- Test SDK dijalankan lokal karena CI upstream antre: `retry::` 267, `send::` 407, `features::groups::` 200, semuanya lulus.
- **Diuji akun nyata** (akun utama → grup `Tes ruwa tahap 2`): dua teks, restart, satu teks lagi; ketiganya `delivered` + `read`, balasan HP B masuk sekali dengan kutipannya. Berjalan 15 menit tanpa error atau webhook ganda.
- **Belum teruji di akun nyata**: kirim ulang grup itu sendiri; tidak ada permintaan kirim ulang selama uji.

### 2026-12-25 — Info channel yang tidak diikuti dan pencarian channel di mode WAHA
- `GET /newsletter/info?newsletter_id=…` untuk channel yang tidak diikuti: setelah ditolak server, diulang tanpa data viewer; `viewer_metadata` menjadi `null`. Jawaban ini lebih lengkap (`name.id`, `update_time`, gambar) daripada untuk channel yang diikuti. Hanya penolakan GraphQL yang diulang, bukan gangguan jaringan.
- WAHA: `channels/search/by-view|by-text` tidak lagi 501. Nilai baku dan pesan validasi menurut DTO WAHA, hasil `ChannelListResult`. `channels/{id}` dan `messages/preview` dengan JID channel yang tidak diikuti ikut berfungsi.
- **Diuji akun nyata** (akun utama, hanya membaca, kedua mode): info channel WhatsApp (tidak diikuti), channel yang diikuti, dan id yang tidak ada (500 `newsletter not found`); jelajah, cari, halaman kedua, kategori, dan pratinjau pesan.
- WAHA meneruskan `limit` baku 50. `startCursor` halaman selalu `null` dari server; halaman kedua didapat dengan `endCursor`.

### 2026-12-25 — Channel: `message-updates`, `directory`, dan event `joined|left|mute`
- `GET /newsletter/message-updates` (hitungan forward/reaksi tanpa isi, `next_after`) dan `GET /newsletter/directory` (jelajah per negara atau cari nama, `next_cursor` opak). Id query direktori diambil dari katalog SDK dan sama dengan GOWA; variabelnya ditulis sendiri karena tipe SDK menganggap `country_codes` satu string.
- Event `newsletter.joined|left|mute` dari `Event::MexNotification`; anggapan lama bahwa SDK tidak menyediakannya sudah tidak berlaku. Golden test dari ketiga contoh `webhook-payload.md`.
- **Perubahan perilaku** `/newsletter/messages`, menyusul GOWA v10.8.0: `next_before` ditambahkan, `count`/`before` yang bukan angka atau kosong kini 400 (dulu 500 atau diabaikan), `count=0` ditolak. `newsletter_id` dengan bagian depan kosong atau tak wajar kini 400 `must be a valid newsletter JID`.
- Isi direktori lebih lengkap daripada `/newsletter/info` (`name.id`, `update_time`, `picture.id/direct_path`) karena dibaca dari JSON mentah.
- **Diuji akun nyata** (akun utama, channel resmi WhatsApp, tanpa mengirim pesan): kelima `view`, pencarian, halaman kedua, dan hitungan pesan (sama dengan `/newsletter/messages`). Ikuti → bisukan → bunyikan → berhenti ikuti lewat API: masing-masing satu webhook; daftar channel kembali seperti semula. `role` di `newsletter.left` datang sebagai `guest`, bukan `subscriber` seperti contoh GOWA.
- Uji pertama menemukan webhook bisukan tidak keluar: server kini memakai `on_user_setting_change`. Formatnya dari kode WhatsApp Web (`WAWebMexNewsletterUserSettingChangeHandler`).
- **Batasan server**: menjelajah direktori dengan lebih dari satu kategori dijawab 400 oleh WhatsApp (di ruwa 500, seperti GOWA). Pencarian bisa memberi halaman kosong dengan `has_more: true`; lanjutkan dengan `next_cursor`.
- Belum diuji: aksi channel dari HP. Mode WAHA tidak berubah.

### 2026-12-25 — SDK kembali ke upstream (`6ccf02b1`)
- PR #2508 diterima upstream 2026-12-24 tanpa perubahan. `Cargo.toml` pindah dari fork ke `oxidezap/whatsapp-rust`; ikut terbawa 5 commit upstream (error kirim/media/koneksi bertipe, `HttpClient` bertipe, builder panggilan, setelan pratinjau tautan, kode stream error). Tanpa migrasi DB; `whatsapp.desc` sama.
- `SendError::Internal` diganti banyak varian bernama. `send_outcome` sengaja tidak berubah: varian yang tak disebut tetap `Uncertain` (Blast `unknown`, tidak diulang).
- SDK kini menyertakan kode stream error di `Disconnected`; webhook tetap `connection_lost`.
- **Diuji akun nyata** (akun utama): login, teks dan tombol lokasi ke HP B, teks ke grup `Tes ruwa tahap 2`; ketiganya `delivered`, pesan masuk diteruskan tanpa ganda.

### 2026-12-25 — Uji akun nyata Blast: batal, video, file, server mati
- Akun utama → HP B dan nomor sendiri, 8 pesan. Batal setelah pesan pertama: baris kedua `cancelled`, tidak terkirim. Video dan PDF dengan caption: `sent`, `delivered`, lampiran terhapus; tampil dan bisa dibuka di HP B, tanpa pesan ganda di keenam uji.
- **SIGTERM** saat video 20 MB dikirim: server menunggu 8,7 dtk sampai baris itu `sent`, lalu berhenti; baris kedua lanjut setelah start.
- **SIGKILL** saat mengunggah video: baris itu `unknown`, HP tidak menerima, baris kedua terkirim sekali setelah start.
- **SIGKILL** ±60 ms setelah tujuan dipesan (teks): pesan sudah keluar dan `delivered`, ruwa mencatat `unknown` dan tidak mengulang. Jadi `unknown` bisa berarti terkirim; jangan diulang tanpa mengecek HP penerima.
- Kedua database lolos `integrity_check` setelah dua kali SIGKILL. SDK memesan counter enkripsi ke disk sebelum mengirim (`src/signal_flush.rs`), jadi kunci pesan tidak terpakai ulang.

### 2026-12-24 — Webhook `message` ganda
- Sebab: pesan yang gagal didekripsi diminta ulang lewat dua jalur, ke pengirim (retry receipt) dan ke HP sendiri (PDO), dan keduanya bisa menjawab. Penangkal SDK (`dispatched_messages`) membandingkan byte persis, padahal `deviceListMetadata` dan thumbnail kedua salinan berbeda. GOWA tidak menyalakan permintaan ke HP, jadi di sana hanya ada satu.
- `src/device/processor/repeat.rs`: salinan kedua (id, chat, pengirim, jenis, teks, dan hash file sama; LID dinormalkan ke PN) tetap disimpan ke storage, tetapi tidak memicu webhook, balasan otomatis, dan tanda baca otomatis. Ingatan 10.000 pesan terakhir per device, tidak bertahan lewat restart. Channel dikecualikan (suntingan memakai id yang sama), begitu juga pesan tanpa isi yang dikenali.
- Mode WAHA tidak berubah: sudah punya penangkal sendiri (`first_seen`).
- Dicocokkan dengan log akun nyata: 11 pasangan ganda di log lama kena, satu suntingan channel tidak.
- **Diuji akun nyata** (akun utama, 10 menit, hanya mengamati): 138 event pesan, tidak ada yang ganda. Satu pesan pulih lewat kedua jalur: webhook sekali, salinan kedua ditahan. Balasan otomatis belum diuji langsung. Empat pesan grup yang gagal didekripsi tidak pernah datang isinya dari pengirim maupun HP selama uji, jadi tidak ada webhook-nya.

### 2026-12-24 — SDK naik ke v0.9.0+ (`f09ab9d1` + PR #2508)
- ruwa lolos kompilasi tanpa penyesuaian. `biz_node` dan `deliver_extra` dihapus karena SDK kini menurunkan `<biz>` yang benar. `src/wa/whatsapp.desc` tidak berubah (hash sama dengan rev baru).
- Empat migrasi baru di `session.db` (direktori bisnis, tipe akun ADV, setelan pratinjau tautan), semuanya hanya menambah. Diuji pada salinan DB akun utama **tanpa jaringan** (`unshare -rn`): dua kali start, identitas akun sama, integritas `ok`; baris yang berkurang hanya `msg_secrets` kedaluwarsa.
- **Diuji akun nyata** (akun utama, biner debug): migrasi 38 → 42, login tanpa pairing ulang, pesan tertunda masuk, restart kedua bersih. Terkirim ke HP B: teks, tombol lokasi, dan teks ke grup `Tes ruwa tahap 2`; ketiganya `delivered` + `read`, tombol lokasi tampil. Sesudah restart, balasan HP B di chat pribadi dan di grup masuk webhook lengkap dengan kutipannya.
- Temuan, bukan akibat upgrade (di log SDK lama 12 dari 1.284 pesan): satu pesan bisa mengirim webhook `message` dua kali dengan `id` sama. Pada uji ini keempatnya pesan yang gagal didekripsi lalu diminta ulang ke HP (PDO). Sudah diperbaiki, lihat entri di atas.
- **Belum diuji**: pairing baru dan kembali ke biner lama sesudah migrasi. Cadangkan `storages/` sebelum naik versi.

### 2026-12-24 — PR upstream untuk `send_location`
- Patch fork (`<biz>` pemanggil menggantikan turunan) tidak diusulkan: penolakan itu keputusan sengaja upstream (PR #1296). Yang diusulkan: SDK sendiri mengirim `v="2" name="send_location"`, PR #2508. Tanpa perubahan API publik.
- **Diuji akun nyata** (ruwa dengan SDK `a2648edf` + patch itu, tanpa `biz_node` ruwa, akun utama → HP B): tombol lokasi tampil, `delivered` + `read`; `quick_reply` tetap tampil dan balasannya masuk webhook. Jadi `privacy_mode_ts` dengan offset SDK tidak menghalangi.
- Di SDK: 401 test `send::` lulus, clippy paket `whatsapp-rust` bersih. Belum diuji: grup dan WhatsApp non-Business.

### 2026-12-24 — `group.info` lengkap dan alasan `device.disconnected`
- `group.info` dibangun dari stanza mentah `w:gp2` (`Event::Notification` + `GroupNotification::try_from_node_ref`), bukan dari `Event::GroupUpdate`: SDK memecah satu notifikasi menjadi satu event per perubahan, sedangkan GOWA mengirim satu `group.info` dengan daftar `changes`. Foto grup lewat `Event::PictureUpdate`. `GroupUpdate` tetap dipakai untuk `group.participants`, `group.joined`, dan ganti nama chat.
- `device.disconnected` kini juga untuk `stream_replaced`, `connect_failure`, dan `client_outdated`. Kegagalan 500/503 tidak dikirim sebagai `connect_failure` karena SDK menyambung ulang sendiri (sama dengan whatsmeow); yang terkirim `connection_lost`.
- **Perubahan perilaku**: `group.info` ganti nama kini juga membawa `changes` dan `changed_by`; perubahan pengaturan lain yang dulu diam kini mengirim webhook. Mode WAHA: `ConnectFailure` dan `ClientOutdated` sudah ditangani di `src/waha/events.rs` tetapi event-nya tidak pernah didaftarkan; kini sesi menjadi `FAILED` (500/503 tidak).
- Golden test dari contoh "Group Settings Change" dan "Device Paired, Connected, and Disconnected".
- **Diuji akun nyata** lewat API di grup baru berisi akun utama saja (akun sudah keluar dari grup itu): nama, deskripsi (isi dan hapus), kunci, izin kirim, persetujuan, pesan sementara (nyala dan mati), reset tautan, foto (pasang dan hapus). 14 perubahan → tepat 14 `group.info`, isi dan `changed_by` benar. `connection_lost` juga terkirim saat koneksi sempat putus sendiri.
- **Diuji dari HP B**: album 4 foto → satu pesan `album` (`expected_image_count` 4) + 4 pesan dengan `album_id` yang sama; reaksi 👍 lalu dihapus → `reaction` kosong + `removed_reaction` 👍; deskripsi grup diubah admin dari HP → satu `group.info`, `changed_by` nomor admin itu (dari LID).
- `POST /group` mewajibkan minimal satu peserta (sama dengan GOWA); untuk grup tanpa orang lain, isi dengan nomor akun sendiri.

### 2026-12-24 — Metadata webhook `message`
- `src/wa/metadata.rs`: `referral`, `conversion`, `media_info`, `album_id`; `src/events/message.rs` menambah `album`, `forwarding_score`, `mentioned_jids`, `expiration`, `interactive_media` (hanya saat unduh otomatis aktif, satu path per header termasuk tiap kartu carousel). Golden test dari contoh "Media Album", "Meta Ads Referral", dan "Conversion Attribution and Media Metadata".
- `referral` juga disimpan sebagai `referral_metadata` pesan masuk (kolomnya sudah ada tetapi selalu kosong). `store_reaction` mengembalikan emoji yang dihapus untuk `removed_reaction`.
- **Perubahan perilaku**: webhook pesan media kini selalu membawa `media_info`; pesan di chat dengan pesan sementara membawa `expiration`.
- Membandingkan semua kunci JSON di `webhook-payload.md` dengan kode menemukan dua selisih lain yang belum tercatat: rincian `group.info` dan alasan `device.disconnected`.

### 2026-12-24 — GOWA `v10.8.0` Langkah 5: Blast
- Migrasi `000012` (`blasts`, `blast_recipients`, `blast_cooldowns`), `src/storage/blast.rs`, `src/usecase/blast/` (`csv.rs` parser + template, `assets.rs` lampiran, `attempt.rs`, `worker.rs`, `dispatch.rs`), `src/http/routes/blast.rs`. Lampiran di `storages/blasts/<id>/<uuid>/attachment`, dihapus saat Blast selesai/batal.
- `sender_ref` di `GET /devices/{id}` dan `GET /devices?include_sender_ref=true`; `blast_sends: true` di `/app/info`; header `X-Device-Id` di rute Blast membaca `+` apa adanya; `Idempotency-Key` kosong/berulang ditolak dan replay bertahan setelah restart (disimpan di DB, bukan cache 24 jam).
- Saat berhenti, server menunggu kirim Blast yang sedang berjalan maks 10 dtk; yang terputus menjadi `unknown` saat start berikutnya.
- Beda kecil dari GOWA: referensi lama `gowa-blast` (pra-v10.8) tidak dikenali karena ruwa belum pernah punya Blast; `sender_ref` memakai waktu buat slot berpresisi detik.
- Test: worker dengan pengirim palsu (`src/usecase/blast/tests.rs`), kontrak ketujuh path di `tests/http.rs`, dan server lokal sementara tanpa akun (startup, 413, bersih-bersih lampiran yatim, shutdown).
- Uji akun nyata (2026-12-24, akun utama → HP B dan nomor sendiri, 5 pesan): Blast teks 2 penerima jeda 5 dtk → jarak 5,2 dtk, `completed`; Blast teks dijeda setelah pesan pertama → tak ada pesan selama 10 dtk, tetap `paused` setelah restart, `resume` mengirim hanya baris kedua; `Idempotency-Key` yang sama setelah restart → `id` sama; Blast gambar + caption → `sent`, lampiran terhapus. Semua di-ack server WhatsApp dan tampil sesuai di kedua HP, tanpa pesan ganda.

### 2026-12-24 — `send_location` tampil di HP
- `biz_node` di `src/usecase/send/interactive.rs` (port GOWA `interactiveNodes`) + `deliver_extra` di `src/usecase/send/mod.rs`; SDK dipindah ke fork (lihat keputusan 2026-12-24).
- **Diuji akun nyata** (HP B Android, WhatsApp Business): tombol "Send Location" tampil, quick reply tetap tampil dengan `<biz>` baru, keduanya `delivered` + `read`. Carousel seragam (dua kartu bergambar, masing-masing satu `quick_reply`) tampil; kartu campuran masih "tidak didukung", jadi penyebabnya bukan `<biz>`.
- Webhook balasan terbukti: ketukan tombol dan ketukan kartu carousel masuk dengan `body`, `selection` (`kind: template`), dan `interactive_reply` yang benar.
- Receipt baru muncul di webhook beberapa menit setelah server menyala karena antrean offline (±3.600 event) diproses dulu.
- `cargo fmt --check`, `cargo clippy --all-targets`, dan `cargo test` lulus dengan SDK dari fork (lib 405, http 72).

### 2026-12-24 — Webhook pesan bisnis dan balasan tombol/daftar
- `src/wa/business.rs`: objek `template`, `buttons`, `product`, `selection`, `interactive_reply` dan teks `interactive`; `body` = teks yang dirender (balasan yang hanya membawa id → `Selected option <id>`). Ringkasan carousel dibatasi 5 tingkat dan 16 KB. `list` mendapat `product_list_info`; `order` mengikuti kontrak (`title`, `status`, `surface`, `catalog_type`, `order_request_message_id`).
- Golden test untuk semua contoh pesan bisnis, balasan, dan order di `webhook-payload.md`, plus kasus dari `business_message_test.go` dan dua bentuk balasan nyata dari uji 2026-12-22 (`templateButtonReplyMessage`, `interactiveResponseMessage`).
- `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 404, http 72). Diuji akun nyata di entri di atas.

### 2026-12-22 — Uji akun nyata GOWA `v10.8.0` (Langkah 2 dan 3)
- **Lulus**: labels (buat, ubah, pasang, filter `/chats`; label bawaan ditolak), mute chat, poll + vote dari API dan dari HP (webhook `poll` `resolved`), `WHATSAPP_WEBHOOK_INCLUDE_RAW`, `/send/interactive` quick reply, `cta_url|copy|call`, dan `single_select` (HP B: Android, WhatsApp Business).
- **Gagal**: `send_location` tidak pernah sampai (tanpa receipt, API tetap SUCCESS); carousel sampai tetapi tampil "your version of WhatsApp doesn't support it"; webhook balasan tombol/daftar tanpa `body` dan `selection` (diperbaiki 2026-12-24).
- **Belum jelas**: `POST /newsletter/mute` sukses dan server melaporkan `mute: on`, tetapi ikon mute tidak muncul di HP. Setelah itu `POST /chat/{newsletter}/mute` juga dicoba (SUCCESS); hasilnya di HP belum dilihat.
- Catatan: peringatan SDK "Offline sync still draining after 60s" tercatat 49 kali saat menyusul ±12 ribu pesan offline.

### 2026-12-22 — Forward media tidak lagi mengirim ulang otomatis
- `src/usecase/message/forward.rs`: `needs_reupload`; blok "gagal → upload ulang → kirim lagi" dihapus; forward media ke newsletter selalu upload ulang (sebelumnya hanya setelah gagal). Kontrak: deskripsi `/message/{message_id}/forward` di `openapi.yaml` `v10.8.0`.
- Belum ada (beda dari GOWA): media yang sudah kedaluwarsa di server tidak diminta ulang ke HP saat upload ulang.
- `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus. Belum diuji dengan akun nyata.

### 2026-12-22 — GOWA `v10.8.0` Langkah 4: send pacing
- `src/device/pacing.rs` (port `send_pacing.go`): jatah harian + percakapan baru per akun per hari UTC, jeda 15 menit setelah 5 penolakan berturut-turut, id pesan yang sama dihitung sekali, alias PN/LID digabung. Hitungan dipulihkan dari chat storage setelah restart (`src/storage/chat/pacing_ops.rs`, index parsial `idx_messages_outgoing`).
- `ApiError.retry_after` → header `Retry-After` untuk 429. Scheduler: `Failure::Deferred` + `ScheduleStore::defer` (percobaan dan id pesan tetap); gagal membaca jatah → coba lagi 30 dtk.
- Forward: penolakan 429 tidak lagi memicu upload ulang media (disempurnakan di entri di atas).
- Test port dari `send_pacing_test.go` + config + storage + scheduler. `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 387, http 72). **Belum diuji dengan akun nyata.**

### 2026-12-22 — GOWA `v10.8.0` Langkah 3: `POST /send/interactive`
- `src/usecase/send/interactive.rs`: validasi port dari `ValidateInteractive` (batas dihitung dalam byte), `params` diteruskan persis seperti dikirim (`serde_json` fitur `raw_value`), `buttons`/`cards` boleh `null`. `send_location` dikirim tanpa amplop, lainnya di dalam view-once; penerima selain kontak/grup → 400.
- Gambar kartu (`media::image::carousel_card`): rotasi EXIF, maks 1280 px, transparan → putih, JPEG q85, thumbnail 160×160. Gagal upload → `INTERNAL_SERVER_ERROR` (bukan `UPLOAD_MEDIA_ERROR`), sama dengan GOWA.
- `.gitignore`: `/statics/media`.
- Contract test di `tests/http.rs` + unit test validasi, bentuk proto, dan gambar. `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 369, http 72). **Belum diuji dengan akun nyata.**

### 2026-12-21 — GOWA `v10.8.0` Langkah 2: `WHATSAPP_WEBHOOK_INCLUDE_RAW`
- Flag `--webhook-include-raw` / `WHATSAPP_WEBHOOK_INCLUDE_RAW` (default `false`, mode WAHA selalu `false`). `src/wa/raw.rs`: `message_json` (unwrap + buang sender-key distribution → protojson), `info_json` (dari `MessageInfo` SDK) dan `sent_info_json` (kiriman API, seperti GOWA `ForwardSentMessage`). Dipasang di processor untuk `message`, `message.reaction|revoked|edited`, termasuk outgoing.
- Dependensi baru `prost-reflect 0.16` (fitur `serde`) + `src/wa/whatsapp.desc` (731 KB, sha256 `f92bd4f5…b071`).
- Golden test `### Raw Message` + test base64/int64/enum. `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus. Belum diuji dengan akun nyata.

### 2026-12-21 — GOWA `v10.8.0` Langkah 2: labels
- `usecase/label.rs`: `GET /labels` (urut `length(id), id`, `type` = nama `ListType`, tanpa sesi → kosong), `POST /labels` (id = id numerik tertinggi + 1), `PATCH /labels/{id}` (hanya field yang dikirim, simpan type/order/list settings), `DELETE /labels/{id}`, `POST /chat/{jid}/label` (`Label added to chat` / `Label removed from chat`); list bawaan (UNREAD dst.) dan label immutable ditolak 400, id tak dikenal 404 `label not found`. Validasi ozzo GOWA (`name` required + not blank, `color` 0–19, `name or color is required`).
- `/chats?label_id=` (filter JID dari keanggotaan SDK, bentuk PN + LID) dan `include_labels` di `/chats` dan `chat_info` `/chat/{jid}/messages` (`labels` dihilangkan bila kosong). `/app/info` `labels: true`.
- `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 357, http 71). Belum diuji dengan akun nyata.

### 2026-12-21 — GOWA `v10.8.0` Langkah 2: poll
- Migrasi `000010` `poll_definitions`; `ChatStore::upsert_poll` (katalog yang lebih baru menang, secret/creator yang sudah ada tidak ditimpa kosong), `poll`, `poll_by_id` (ambigu bila id ada di dua chat), `append_poll_option` (idempoten per hash).
- Definisi disimpan dari pesan live (`store_incoming`), poll terkirim lewat API (`store_sent`) dan history sync (`WebMessageInfo.messageSecret`); `storage_text` poll = `📊 <pertanyaan>` (dulu poll dari history terbuang).
- Webhook `message`: objek `poll` (`creation|vote|edit|add_option`, `resolved|partially_resolved|definition_missing|decrypt_failed`), `body` dari `pollWebhookBody` bila kosong (`src/events/poll.rs`; dekripsi lewat `Resolver`: `polls().decrypt_vote_raw`, `message_edit::decrypt_secret_encrypted_with_fallback`). Golden test dari `### Poll Messages` (4 contoh) + kasus degradasi + edit.
- `POST /message/{message_id}/poll-vote` (`usecase/message/poll_vote.rs`): validasi ozzo, cari pesan di chat/LID/PN, `checkPollOptions`, kirim via `polls().vote_raw`; `/app/info` `poll_vote: true`.
- `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 355, http 69). Belum diuji dengan akun nyata.

### 2026-12-21 — GOWA `v10.8.0` Langkah 2 (sebagian)
- Commit `4f05936`: `POST /user/about` (trim, 1–139 karakter), `DELETE /user/avatar`, `POST /chat/{jid}/mute` (hanya JSON; `duration_seconds` 0/28800/604800, `null` ditolak), `POST /chat/{jid}/delete` (modul `usecase/chat_manage.rs`, storage `newest_message` + `delete_chat_history`).
- Commit `5bb2529`: `POST /group/member-add-mode|join-approval` (validasi regex grup GOWA), `/user/my/groups` `search` + urut + `participants`, `is_business` (migrasi `000009`).
- Commit `4a92fed`: `POST /newsletter/create|mute|unmute` (body rusak → `VALIDATION_ERROR` `Invalid newsletter request body`), `/send/link` `preview_title|description|thumbnail_url` (halaman tidak di-fetch bila ada field kustom), `/send/message` ke `status@broadcast` `background_color|text_color|font`.
- `/app/info`: `profile_about`, `remove_avatar`, `chat_mute`, `delete_chat`, `group_membership_settings`, `newsletter_management`, `custom_link_preview`, `status_styling` = `true`.
- Ditunda: labels dan poll-vote (masing-masing butuh storage + sinkron event; lihat Langkah berikutnya), `WHATSAPP_WEBHOOK_INCLUDE_RAW` (butuh keputusan protojson).
- Contract test baru di `tests/http.rs` untuk semua endpoint di atas + unit test storage/validasi. `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus (lib 346, http 68). Belum diuji dengan akun nyata.

### 2026-12-21 — GOWA `v10.8.0` Langkah 1 (snapshot + perubahan perilaku)
- Analisis `v10.2.0` → `v10.8.0` (diff `openapi.yaml`/`webhook-payload.md`/`.env.example` + release notes `v10.3.0`–`v10.8.0`): 26 path baru, tanpa path dihapus; daftar lengkap jadi checklist `PLAN.md` "GOWA v10.8.0" (Langkah 1–5).
- Snapshot `docs/upstream/` diganti ke `v10.8.0` (`d65f2149`). Contract test webhook yang ada tetap lulus (payload lama tak berubah).
- Validasi akun (lihat keputusan): `src/usecase/send/mod.rs` `resolve_recipient`/`send_recipient`/`registered_recipient`/`resolve_mentions`; parameter `account_validation` dihapus dari usecase chat/grup/user/message dan route-nya.
- Webhook: `retry_wait` (equal jitter), `delivery_budget` (65 s default) di `src/webhook/mod.rs`.
- `/app/info` (12 flag + `chatwoot_device_auto_create`, `video_calls`, `webhook_headers`), chat-presence → LID (`presence_target`), auto-mark-read lewati `status@broadcast`, `X-Device-Id` `QueryUnescape`, `is_http_url` (GOWA `httpURL`) untuk media/link/sticker/update link.
- Tidak perlu diubah: `pin` (default 7 hari tetap di server GOWA), nama dokumen dari URL (sudah di-decode).
- Test baru: `retry_waits_use_equal_jitter`, `delivery_budget_matches_gowa`, `removed_gowa_flags_refuse_to_start`, `auto_mark_read_skips_own_messages_and_status`, `chat_presence_prefers_known_lid`, `device_header_is_query_unescaped`, assert key `/app/info` di `v10_app_info_and_prometheus_metrics`, kasus userinfo di test `validate_source`. `cargo fmt`, `clippy --all-targets` bersih, `cargo test` lulus. Belum diuji dengan akun nyata (lookup nomor + chat-presence LID).

### 2026-12-17 — Rilis `v0.2.1`
- Patch: flag CLI `ruwa gowa` disamakan dengan GOWA (`--autoreply`, flag pendek, bentuk boolean; lihat entri di bawah). Tanpa perubahan perilaku API. Commit `chore(release): v0.2.1`, tag `v0.2.1`; tag dipasang setelah CI `main` hijau.
- Workflow Release: job `build darwin_arm64` gagal pertama kali ("job was not acquired by Runner", antrean runner macOS arm64 penuh), bukan masalah kode; diulang hanya job yang gagal lewat `gh api -X POST repos/fadlee/ruwa-gateway/actions/runs/{id}/rerun-failed-jobs` (wrapper `gh` lokal tidak punya `gh run rerun --failed`) dan sukses. Hasil: 8 binary + `checksums.txt` di GitHub Release `v0.2.1` (bukan pre-release), job `docker image` sukses (`ghcr.io/fadlee/ruwa-gateway:0.2.1`, `latest`). Catatan rilis otomatis diganti tulisan tangan (Inggris, gaya `v0.2.0`) lewat `gh api -X PATCH .../releases/{id} -F body=@file`: tanpa perubahan API, alias `--auto-reply`, bentuk boolean, flag pendek, dan daftar flag GOWA yang belum ada.

### 2026-12-17 — Flag CLI `ruwa gowa` disamakan dengan GOWA
- `--autoreply` (GOWA) jadi nama utama; `--auto-reply` (v0.2.0, salah eja sejak scaffold) tetap diterima sebagai alias. Env `WHATSAPP_AUTO_REPLY` tidak berubah.
- Flag pendek `-p -H -d -b -w`. Semua 17 flag boolean seragam (`num_args = 0..=1`, `default_missing_value = "true"`): `--flag`, `--flag=false`, `--flag false` semuanya valid; sebelumnya campur antara `SetTrue` (tak menerima nilai) dan `Set` (wajib nilai), sehingga `--debug=true` atau `--full-history-sync` tanpa nilai gagal.
- Test: `autoreply_matches_gowa_and_keeps_the_old_spelling`, `short_flags_match_gowa`, `booleans_take_no_value_equals_or_a_separate_value`. SPEC §7 dan README (`gowa --help`) diperbarui. Mode WAHA tidak disentuh.
- Belum ada (fitur, bukan nama): `--media-storage`, `--mcp-enabled`, `--db-keys-uri`, `--chat-storage-uri`, `--chatwoot-*`.

### 2026-12-17 — Rilis `v0.2.0`
- Naik minor karena perubahan perilaku: origin guard (403 `CROSS_SITE_REQUEST_BLOCKED` untuk mutasi lintas origin dari browser) dan subcommand `rest` → `gowa` (alias tetap; `CMD` Docker berubah). Membawa 9 commit sejak `v0.1.2`: `APP_TRUSTED_ORIGINS`, upload media newsletter, `WHATSAPP_FULL_HISTORY_*`, WAHA `noweb.store.fullSync`, subcommand `gowa`, README Inggris. Commit `chore(release): v0.2.0`, tag `v0.2.0`; CI `main` hijau sebelum tag. Workflow Release sukses tanpa rerun: 8 binary + `checksums.txt`, image `ghcr.io/fadlee/ruwa-gateway:0.2.0` dan `latest` (amd64, arm64, arm). Catatan rilis otomatis diganti tulisan tangan lewat `gh api -X PATCH .../releases/{id}` (wrapper `gh` lokal tidak punya `release edit`): peringatan upgrade origin guard dan `rest` → `gowa`. Riwayat penuh belum diuji live (dicatat di catatan rilis).
- Gotcha: disk lokal penuh (sisa 127 MB) membuat link test gagal (`linking with cc failed`); `target/` sudah 69 GB, `target/debug/incremental` (30 GB) dihapus.

### 2026-12-17 — Subcommand `gowa`
- `about` CLI, deskripsi crate, dan doc `lib.rs` → "WhatsApp REST API compatible with GOWA and WAHA".
- `Command::Rest` → `Command::Gowa` dengan alias `rest`; Dockerfile `CMD ["gowa"]`; README, SPEC, MANUAL-TEST, CLAUDE.md, komentar kode. Test `gowa_subcommand_keeps_rest_as_an_alias`.

### 2026-12-17 — WAHA `config.noweb.store.fullSync`
- `waha::session::full_sync()` + `DeviceInstance::{set_full_history, full_history}`; `FullHistory::default()` = default GOWA. Test unit `full_sync` (kosong, `false`, string, `true`) + contract `noweb_full_sync_requests_the_full_history_on_pairing` (POST aktif → PUT mati). `cargo test`: 328 (+1 ignored) + 59 lolos; clippy bersih.

### 2026-12-17 — `WHATSAPP_FULL_HISTORY_*`
- Config 3 flag/env, `DeviceOptions.full_history` (`FullHistory {days, size_mb}`), `device_props()` di `device/instance.rs`, `store_history` menerima `FULL`. SPEC §7, PLAN, README diperbarui.
- Test: config (default mati, nilai aktif, 0/`30d` ditolak), `device_props` (tanpa/dengan full history, flag kapabilitas SDK tetap), ingest `FULL` setelah bootstrap (pesan lama tersimpan, `last_message_time` dan expiration tidak mundur). `cargo test`: 327 (+1 ignored) + 59 lolos; clippy bersih. Belum diuji live (butuh pairing baru).

### 2026-12-17 — Uji live mode WAHA lewat proxy SOCKS5
- Proxy SOCKS5 lokal (skrip Python asyncio, RFC 1928 CONNECT + auth user/pass RFC 1929, log tiap target). `ruwa waha` dengan `WHATSAPP_PROXY_SERVER=127.0.0.1:1080` + `_SCHEME=socks5` + `_USERNAME|_PASSWORD`: sesi `default` WORKING; log proxy menunjukkan `web.whatsapp.com:443` dan CDN media (`media-*.cdn.whatsapp.net`) lewat proxy dengan nama host (atyp 3, DNS di proxy).
- Probe global (`proxy` di body) dan per sesi (`source: environment`): `info`, `connect`, `http` (HEAD `web.whatsapp.com` 200), `exit-ip` (ifconfig.me), `websocket` ke `wss://echo.websocket.org` (tanpa ping: 0 kirim / 1 terima = sapaan server, sesuai default `pingInterval: 0`; ping 1 dtk: 5/5 dan 3/4). Gagal: password salah → `PROXY_AUTH_FAILED`, host target tak ter-resolve di proxy → SOCKS reply 4 → `PROXY_REJECTED` (proxy hanya melapor "host unreachable"; `PROXY_HOST_NOT_FOUND` tetap untuk host proxy yang gagal di-resolve lokal), proxy mati → `PROXY_CONNECTION_REFUSED`.
- `media/convert/voice` (base64 mp3) → 201 Ogg Opus mono 48 kHz + `output.opus`; `convert/video` (data URL mp4, `Accept: application/json`) → `Base64File` (`mimetype` + `data`, tanpa `filename` sesuai skema) berisi MP4 h264 640×360 + aac; body kosong → 422. Convert tidak menghasilkan trafik proxy (ffmpeg lokal; `url` diunduh langsung, bukan lewat proxy sesi).

### 2026-12-17 — Upload media ke newsletter (`UploadNewsletter`)
- `src/wa/media.rs` (`Uploaded`, builder image/video/document/audio/sticker), `src/wa/newsletter.rs` (`upload`, `stanza`, `send`); `usecase::send::{upload, image_message, video_message, audio_message}` menerima penerima dan mengembalikan handle (`MediaMessage`), `deliver_media`; forward re-upload membawa handle; status WAHA memakai penerima `status@broadcast`. Dependensi `bytes` (sudah ada di lockfile).
- Test unit: path upload, URL (token berpadding, auth/token ter-encode), stanza (`media_id`, `type=media`, `mediatype`), builder plaintext vs terenkripsi. `cargo test`: 323 (+1 ignored) + 59 lolos; clippy bersih. **Belum diuji live.**
- Uji live (akun `default`, saluran milik sendiri tanpa pengikut): teks, gambar, file PDF, stiker, video MP4, audio MP3, forward `force_reupload`, dan voice note (`ptt=true`) → semua SUCCESS tanpa nack, tercatat `media` di `/newsletter/messages`, dan `/newsletter/messages/{id}/download` mengembalikan file utuh (JPEG, PDF, WebP, MP4, MP3); download media saluran tanpa `media_key` ikut terbukti. Di HP: gambar, video, stiker, voice note tampil/diputar; file dan audio non-PTT tampil "your version of WhatsApp doesn't support it" (batasan jenis pesan saluran, bukan versi aplikasi 2.26.49.80).

### 2026-12-17 — `APP_TRUSTED_ORIGINS` + browser origin guard; README Inggris
- `src/http/origin.rs` (port GOWA `config/origin.go` + `middleware/origin.go`): middleware `guard` di grup ber-auth, extractor `WebSocketOrigin` untuk `/ws` dan `/call/audio`; config `--trusted-origins` / `APP_TRUSTED_ORIGINS`, `Settings.trusted_origins`. `forwarded::host` dipisah dari `forwarded::origin`.
- Test: unit (normalisasi origin, aturan sumber, origin app/ekstensi, CORS spesifik, GET pengubah + alias `reset`), contract (`cross_site_mutation_is_blocked`, `mutating_gets_are_guarded`, `basic_auth_runs_before_the_origin_guard`, WS `untrusted_browser_origin_is_refused_before_upgrade`).
- README ditulis ulang dalam bahasa Inggris: dua mode, tabel komparasi ruwa vs GOWA vs WAHA, quick start, konfigurasi, keamanan, yang belum didukung.

### 2026-12-17 — Rilis `v0.1.2`
- Membawa mode WAHA tahap 2–4 (12 commit sejak `v0.1.1`). Commit `chore(release): v0.1.2`, tag `v0.1.2`; CI `main` hijau sebelum tag. Workflow Release sukses tanpa rerun: 8 binary (darwin amd64/arm64, linux 386/amd64/arm64/armv7, windows 386/amd64) + `checksums.txt` + image Docker.

### 2026-12-17 — Mode WAHA tahap 4
- Observability (`server/status|environment|stop`), media convert (`voice|video`), proxy (5 global + 5 per sesi), `sessions/{session}/timelock|capping`; `me.reachoutTimelock|messageCapping`; WORKING diterbitkan ulang saat timelock/capping berubah (tumpuk WORKING dengan data sama diabaikan, timelock aktif kedaluwarsa sendiri saat `timeEnforcementEnds`).
- Modul baru: `waha/{proxy,restrictions}.rs`, `waha/routes/{server,media,proxy}.rs`; `wa/proxy.rs` mendapat `connect_proxy`, `tls_client`, `ProxyDialer::tunnel` publik, dan error bertipe `ConnectRefused`; `media/ffmpeg.rs` mendapat `to_whatsapp_mp4`. Dependensi normal `tokio-tungstenite` 0.28 + `futures-util` (sudah ada di lockfile).
- Test: rute ada di spec, bentuk respons (`ServerStatusResponse`, `StopResponse`, `ProxyInfo`, `Proxy*Result`, `Base64File`, `ReachoutTimelockData`, `MessageCappingData`, `MeInfo`, `WASessionStatusBody` dengan data), validasi 400 ala class-validator, probe lewat proxy palsu (tunnel, chunked, 407/403, timeout, WebSocket echo + putus), aturan tracker, kedaluwarsa timelock (waktu terjeda), konversi ffmpeg nyata. `cargo test`: 313 (+1 ignored) + 55 lolos; fmt, clippy bersih.
- Smoke test lokal (akun nyata, sesi `default`, `WHATSAPP_PROXY_SERVER` → proxy CONNECT lokal; koneksi WhatsApp lewat proxy itu juga berhasil): capping terambil otomatis saat connect (`NONE`, `totalQuota -1`), `timelock` (tidak aktif), `me` membawa kedua field, `proxy/info` sesi → `source: environment`; probe `connect`, `http` (HEAD `web.whatsapp.com` 302, GET Cloudflare trace), `exit-ip` (ifconfig.me, trace, ipinfo JSON), 407 → `PROXY_AUTH_FAILED`, DNS gagal → `PROXY_HOST_NOT_FOUND`, `websocket` ke `wss://echo.websocket.org` 5 dtk (5 kirim / 5 terima); `convert/voice` dari mp3 contoh WAHA → Ogg Opus mono 48 kHz (biner + header lampiran), `convert/video` → MP4 lewat `Accept: application/json`; `server/status`, `environment`, lalu `server/stop` → proses keluar ±2 dtk dengan sesi tertutup rapi, autostart tetap.

### 2026-12-17 — Mode WAHA tahap 3
- Labels (7 endpoint), lids (4), status (6), channels (14), events (1); webhook `label.upsert|deleted|chat.added|chat.deleted`, `event.response(.failed)`.
- Modul baru: `waha/{labels,channels,rsvp}.rs`, `waha/routes/{labels,lids,status,channels,events}.rs`; refactor builder media di `usecase/send/media.rs`.
- Contract test: rute ada di spec, golden test keenam event baru, validasi-dulu, bentuk respons, roundtrip enkripsi RSVP. `cargo test`: 282 + 55 lolos; clippy bersih.
- Uji akun nyata (read-only): `labels` (7 list termasuk bawaan), `labels/chats/{lid}`, `labels/4/chats`, `lids/count` (6479), `lids`, `lids/{lid}`, `lids/pn/{pn}`, `channels`, `channels/{id}`, `messages/preview` via kode invite, `search/views`, `status/new-message-id`.
- Uji akun nyata (tulis, ke nomor sendiri, semua dibersihkan): label buat (id berikutnya `8`) → 422 duplikat (nama beda kapital/spasi) → ubah → `PUT labels/chats` pasang/lepas → hapus; webhook `label.upsert`, `label.chat.added`, `label.chat.deleted`, `label.deleted` keluar (SDK memancarkan event juga untuk patch dari API, sama dengan GOWS). `POST events` → `message.any` `source: "api"`. `status/text` dan `status/image` (base64) ke nomor sendiri lalu `status/delete`. `channels/{id}/mute|unmute` → 201 `{}`.
- Uji lanjutan: `status/voice` (mp3 → OGG Opus) dan `status/video` (mp4) ke nomor sendiri lalu dihapus; channel `unfollow` → `follow` (role kembali `SUBSCRIBER`); `POST channels` → `role: OWNER`, muncul di `?role=OWNER`, `DELETE` → 200 dan hilang dari daftar.
- RSVP: jalur penuh (secret disimpan lewat store sesi → RSVP terenkripsi dengan LID pembuat → dibuka lewat pasangan PN/LID → payload `event.response`) diuji di `rsvp_opens_with_kept_event_and_alias_forms`; `cargo test`: 283 + 55 lolos.
- Uji RSVP akun nyata: event ke chat nomor sendiri tidak tampil di HP (dikirim sebelum fix di bawah; belum dicek ulang). Ke nomor kedua: event terkirim (ack `DEVICE`) tetapi **tidak tampil** sampai `isCanceled: false` diisi eksplisit → fix. Setelah itu "Hadir" lalu "Mungkin" dari HP nomor kedua → `event.response` (`response: MAYBE`, penjawab `@lid` + `SenderAlt` PN, dibuka lewat alias LID), `eventCreationKey.id` = `true_<lid>_<id event>`.
- Batasan SDK: `GET channels/{id}` dengan JID untuk channel yang **tidak diikuti** → 500 `MEX GraphQL error: code=405 Not Allowed` (`get_metadata` mengirim `view_role: GUEST`); lewat kode undangan berhasil. Begitu juga `messages/preview` dengan JID channel yang tidak diikuti.
- Catatan: `PUT labels/chats` dengan id label yang tidak ada tetap diterima server (asosiasi yatim) — GOWS juga tidak memeriksa.

### 2026-12-16 — Uji akun nyata grup WAHA tahap 2 (sisa)
- Berhasil: `POST groups` (tanpa peserta) → `group.v2.join`; `invite-code`, `join-info` (link dengan query `?s=sh&p=a&iam=2`); archive/unarchive; pin/unpin pesan (terlihat di HP); add/remove peserta → `group.v2.participants` join/leave (termasuk keluar sendiri); `membership-approval` → `group.v2.update`; join-request `revoked`, approve (peserta masuk), `rejected`; `groups/join` lewat link → `group.v2.join` lengkap, `leave` → `group.v2.leave` + `participants` leave; unduh media riwayat 3 hari lalu.
- Fix: webhook join-request `created` tidak pernah keluar (stanza tanpa `<requested_user>`) → pakai penulis notifikasi; `revoked` kini membawa `requesterPn`. Golden test baru. `cargo test`: 268 + 55 lolos; clippy bersih.
- Diuji dengan nomor kedua milik user; grup uji `ruwa test grup` (`120363414681220810@g.us`) masih ada. (2026-12-24: sudah tidak bisa diakses, `item-not-found`; yang tersisa `Tes ruwa tahap 2`, adminnya nomor kedua.)

### 2026-12-16 — Uji akun nyata mode WAHA tahap 2
- Berhasil: profile, riwayat `chats/*/messages` (desc/asc, ack), overview, foto chat, kontak, `groups` (180 grup ~6 dtk, `exclude=participants`), detail/peserta/setting/invite grup; `sendPoll` → `poll.vote` terdekripsi (`["Apel"]`, lalu `["Apel","Mangga"]`), `sendPollVote` muncul di HP; `presence.update` typing/paused (setelah online + subscribe); `call.received` → `calls/reject` → `call.rejected`; ubah subjek/deskripsi → `group.v2.update`; promote/demote → `group.v2.participants`; tag anggota → `group.v2.participants.tag`; announce dan approval → `group.v2.update`.
- Fix: `GET participants/v2/tags*` kosong karena tag tidak tersimpan di metadata server → store tag per sesi.

### 2026-12-16 — Mode WAHA tahap 2
- Profile, presence, calls, contacts, chatting tambahan, chats (16 + `GET /api/messages`), groups (39), `sendPollVote`; event `presence.update`, `call.*`, `poll.vote(.failed)`, `group.v2.*` (termasuk `participants.join-request` dan `participants.tag`).
- Modul baru: `waha/{presence,cache,polls,groups}.rs`, `waha/routes/{profile,contacts,chats,groups}.rs`; migrasi `waha_polls`.
- Contract test semua route terhadap `openapi.json` + golden test semua event baru (validator skema). `cargo test`: 267 + 55 lolos; clippy bersih.

### 2026-12-16 — Uji grup mode WAHA (akun nyata)
- Pesan masuk grup (`participant` LID), `sendText` + reply ke grup, `message.any` `source: "api"`, `message.ack.group` (`READ`/`DEVICE`, id cocok dengan id kirim): berhasil.
- Fix: reaction ke pesan kita di grup keluar `false_…_<LID kita>` → kini `true_…_<nomor kita>@c.us` (`events::Me` membawa PN + LID sendiri).
- Rilis `v0.1.1` terbit; job `darwin_amd64` sempat dibatalkan GitHub (antre runner macOS 15 menit) dan berhasil setelah rerun.

### 2026-12-16 — Uji `sendSeen` dan `request-code` (akun nyata)
- `sendSeen` dengan `messageIds` hanya menandai pesan itu; tanpa id menandai semua pesan masuk 7 hari terakhir.
- Fix: `sendSeen` tanpa id dengan `chatId` `@lid` tidak menemukan pesan (chat pribadi disimpan di bawah nomor HP) → kini juga dicari lewat PN hasil `resolve_recipient`.
- `request-code` → kode 8 karakter, login berhasil (sesi `WORKING`, `me` lengkap); percobaan pertama ditolak HP ("incorrect code"), kemungkinan salah ketik `S`/`5` atau `A`/`4`. `DELETE /api/sessions/{name}` logout di WhatsApp lalu hapus slot.

### 2026-12-16 — Rilis `v0.1.1`
- `v0.1.0` tidak bisa tersambung ke WhatsApp (fitur `ring` whatsapp-rust tidak aktif → `No rustls crypto provider configured`). `v0.1.1` membawa fix itu + mode WAHA tahap 1.
- Diuji di akun nyata: pindah `waha` → `rest` tanpa scan ulang, device langsung `connected`, `/send/message` terkirim.

### 2026-12-16 — Uji akun nyata mode WAHA
- Login QR, kirim teks/gambar/lokasi/kontak/poll/reply/reaction/typing, terima teks/foto/voice/edit/hapus/reaction, unduh media via `/api/files` (401 tanpa key): berhasil.
- Fix dari temuan: `to_cus` mengenali `@hosted.lid`; dedup ack/pesan ala WAHA; `reaction.messageId` di chat pribadi.

### 2026-12-16 — Mode WAHA tahap 1 (`ruwa waha`)
- `Command::Waha` + `WahaConfig` (env WAHA, `PORT` menang atas `WHATSAPP_API_PORT`, kunci lemah → kunci acak yang di-log, `WAHA_NO_API_KEY`, `sha512:` key).
- Device layer: `Observer`/`Observation`, `DeviceOptions.create_default|restore_paired`, `Dispatcher::disabled()`; `ruwa rest` tetap sama (observer `None`). Migrasi `waha_sessions` (config JSON + `autostart`).
- `src/waha/`: `ids` (`@c.us`, serialized message id GOWS), `error` (bentuk NestJS + 422 sesi), `auth`, `webhook` (envelope `evt_<ulid>`, wildcard `*`/`message.*`, HMAC sha512, retry linear/exponential/constant, custom header), `session` (CRUD, start/stop/restart/logout, status + riwayat 3 terakhir), `message` (`WAMessage`, unduh media), `events`, `routes/*`.
- Contract test: semua rute ada di `openapi.json`; respons `SessionDTO`/`SessionInfo`/`WAHAEnvironment` dan golden webhook tiap event divalidasi ke skema spec.
- Fix: fitur `ring` whatsapp-rust (sebelumnya koneksi WhatsApp gagal di kedua mode). Dev-dep `tokio` `test-util` untuk test waktu terjeda.
- Smoke test lokal: sesi → STARTING → SCAN_QR_CODE, QR PNG/base64/raw, stop, webhook `session.status` (metadata, HMAC, custom header) diterima listener. fmt, clippy bersih; 302 test lolos.


### 2026-12-16 — Persiapan mode WAHA (`ruwa waha`)
- Kajian WAHA (`devlikeapro/waha` `2026.11.1`): sekitar 25 controller, 176 path, 31 event webhook; bisa diadaptasi di atas `usecase/` yang sudah ada.
- Snapshot kontrak ke `docs/upstream/waha/` (`openapi.json` termasuk `webhooks`, `waha.env.example`).
- Refactor tanpa perubahan perilaku: `server::run` dipecah menjadi `EngineOptions` + `Engine::start` (DB, device manager, presence pulse) + `Engine::serve` (listen, graceful shutdown); `ruwa rest` dipindah ke atasnya. Log proxy kini `applied outbound proxy` (tanpa menyebut nama env). fmt, clippy, dan 264 test lolos.

### 2026-12-14 — Migrasi penuh ke GOWA `v10.2.0` (Tahap A + B) & bump `whatsapp-rust` `0.8.0`
- Upstream snapshot `docs/upstream/` diperbarui ke GOWA `v10.2.0` (`dda4ef2`); `whatsapp-rust` di-bump ke `a2648ed` (`0.8.0`) dengan fitur `voip-mlow` + `voip-relay-native`.
- Migrasi kontrak v10: hapus legacy `/app/*` per-device, `POST /devices/{id}/login/code` via JSON body, `409 DEVICE_NOT_READY`, `GET /app/info` (`login_code_body`, `device_proxy`, `statics_require_auth`, `voip`), proxy per-device (`GET/PUT /devices/{id}/proxy`, `POST /devices/{id}/proxy/check`), `APP_STATICS_REQUIRE_AUTH`.
- Pagination standar `{data, pagination}` (`src/http/pagination.rs`) + validasi query ketat + schema `snake_case` (`/group/info`, `/user/my/groups`, `/user/info`).
- Webhook v10 (`device_id` = slot ID, `device_jid` = JID akun, hapus `session_id`, top-level `timestamp`, `X-Webhook-*` headers, `WHATSAPP_WEBHOOK_MAX_ATTEMPTS|RETRY_DELAY|TIMEOUT|HEADERS`, per-device `webhook_headers` + masking `*_set`, `mentions_everyone`, `group_mentions`, `device.paired|connected|disconnected`, `call.accept|reject|terminate`).
- Endpoint baru: `POST /chat/{jid}/read`, `POST /message/{id}/pin|unpin`, `POST /user/block|unblock`, `GET /user/my/blocklist`, `GET /call/logs`, `GET /metrics` (Prometheus), `Idempotency-Key` (`src/http/idempotency.rs`), dan `preview_type` link preview.
- Native VoIP (`v10.2.0`): `src/wa/voip.rs`, `src/usecase/voip.rs`, `src/http/routes/call.rs` (`WHATSAPP_VOIP_ENABLED`, `POST /call/start|answer|hangup|media`, `GET /call/status|recording`, WebSocket `GET /call/audio` 16 kHz mono 60 ms PCM, playback `ffmpeg`, recording WAV TTL 10 menit).

### 2026-12-08 — Refactor struktural modul besar (zero behavior change)
- `src/usecase/schedule/`: gabungkan `schedule.rs`, `schedule_time.rs`, dan `schedule_dispatch.rs` menjadi `mod.rs`, `worker.rs`, `time.rs`, `dispatch.rs`, `tests.rs`.
- `src/usecase/send/`: gabungkan `send.rs` dan `send_media.rs` menjadi `mod.rs`, `media.rs`, `rich.rs`, `presence.rs`, `sticker.rs`, `poll.rs` (re-export penuh di `usecase::send`).
- `src/usecase/message/`: pecah `message.rs` menjadi `mod.rs`, `update.rs`, `forward.rs`, `download.rs`.
- `src/usecase/group/`: pecah `group.rs` menjadi `mod.rs`, `participants.rs`, `settings.rs`, `info.rs`.
- `src/usecase/user/`: pecah `user.rs` menjadi `mod.rs`, `contacts.rs`, `avatar.rs`, `business.rs`.
- `src/storage/chat/`: pecah `chat.rs` menjadi `mod.rs`, `models.rs`, `chat_ops.rs`, `message_ops.rs`, `contact_ops.rs`, `tests.rs`.
- `src/events/`: pecah `events/mod.rs` menjadi `mod.rs`, `message.rs`, `receipt.rs`, `device.rs`, `group.rs`, `misc.rs`, `tests.rs`.
- `src/device/processor/`: pecah `processor.rs` menjadi `mod.rs`, `auto.rs`, `resolver.rs`.
- Verifikasi: `cargo fmt`, `cargo clippy --all-targets -j 1 -- -D warnings`, dan `cargo test -j 1` (205 unit + 51 HTTP/WS) semua hijau. Tidak ada lagi file >1.000 baris di `src/`.

### 2026-11-24 — JSON `/group/info` dicocokkan dengan whatsmeow + `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS`
- Sumber acuan: GOWA `usecase/group.go` (`response.Data = *groupInfo`, tanpa olahan) + whatsmeow `types/group.go`,
  `group.go` (`parseGroupNode`, `parseParticipant`) di commit pin GOWA.
- Perbaikan `group_info_json`: tambah `Suspended`; `ParticipantCount` dari `size`; `AnnounceVersionID` = `admin_version_id`;
  `DefaultMembershipApprovalMode` = `request_required` dari `parent_membership_approval_required`; `IsEphemeral` = ada node
  `<ephemeral>`; `DisplayName` dari `details.display_name` (sebelumnya nama kontak); `Participants` kosong → `null`; waktu UTC;
  peserta PN selalu `PhoneNumber = JID`; grup terpotong kini lengkap 32 key. `group_info_values` tak lagi query kontak.
- `created_at` (`/group/info-from-link`) dan `requested_at` (`/group/participant-requests`) juga UTC.
- `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS` (`--webhook-all-device-receipts`): `should_forward_receipt(r, all_devices)`,
  `DeviceOptions`/`MediaSettings.all_device_receipts`.
- Test: `group_info_uses_whatsmeow_field_names` (diperluas: urutan & jumlah key), `group_participant_matches_parse_participant`,
  `receipt_forwarding_rules` + kasus all-device, config.
- Disk penuh saat build: `target/debug` 68 GB; `target/debug/incremental` (29 GB) dihapus.

### 2026-11-24 — `APP_TRUSTED_PROXIES`, `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL`, `WHATSAPP_IGNORE_STATUS_MEDIA`
- `src/http/forwarded.rs` (extractor `PublicOrigin`, `is_trusted`, skema ala Fiber), `Settings.trusted_proxies`,
  `Config::trusted_proxies` + `ConfigError::InvalidTrustedProxy`, server pakai `ConnectInfo`; `public_url` lama di `app.rs`
  diganti `qr_link`; `file_url` download pesan/newsletter lewat `PublicOrigin`. Dep `ipnet`.
- `webhook::Dispatcher::legs` + `WebhookConfig.merge_global`; `Resolver::ignore_status_media` (default `false`),
  `DeviceOptions.ignore_status_media` → `MediaSettings`.
- Test: 3 unit `http::forwarded`, `config::trusted_proxies_merge_global_and_status_media`, `webhook::merge_global_adds_global_leg`,
  `events::ignore_status_media_keeps_url_form` (test lama `public_url_prefers_forwarded_headers` dihapus).
  Live: `qr_link` = `https://wa.example.com/...` dengan `APP_TRUSTED_PROXIES=127.0.0.0/8`, `http://127.0.0.1:3102/...` tanpa env
  (header forwarded sama); CIDR salah → gagal start.

### 2026-11-24 — `WHATSAPP_PROXY`, `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`, `APP_TIMEZONE` + rapikan dokumen
- `src/wa/proxy.rs` (parse/sensor URL, `ProxyDialer` SOCKS5/HTTP/HTTPS, agent ureq), `config.rs` (3 flag + `ProxySetting`,
  `Config::proxy`, `parse_timezone`, `ConfigError::InvalidProxy`), `DeviceOptions.proxy|include_outgoing`, builder bot di
  `instance.rs`; `processor::JobKind::Sent` + `DeviceInstance::report_sent` (+`outbox`, `me` lewat `Arc::new_cyclic`),
  `send::sent_view`; `events::{set_app_timezone, rfc3339_in, app_rfc3339}`; deps `ureq` (`socks-proxy`), `url`.
- Test: 8 unit `wa::proxy` (parse/sensor, SOCKS5 auth+domain, penolakan, CONNECT auth/IPv6/non-2xx, dialer lewat socket
  sungguhan), `config::proxy_timezone_and_outgoing`, `rfc3339_in_zone_matches_go`, `api_sent_message_payload`.
  Live: QR lewat proxy HTTP dan SOCKS5 lokal (berhasil), config salah → gagal start tanpa membocorkan password.
- Dokumen: status/langkah berikutnya ditulis ulang (analisis cakupan vs GOWA), catatan usang dibuang (forward terjadwal,
  presence pulse, `APP_TIMEZONE`, live-updates, workflow GitHub), tabel config SPEC §7 dilengkapi, checklist config di PLAN.

### 2026-11-24 — Update gowa-ui berkala + retry (rc.2)
- `src/ui.rs`: `update_loop` (retry/backoff, jitter), `Outcome`, pin SHA-256, token, `api_base` (untuk test), `{error:#}`; `config.rs`: `APP_UI_UPDATE_INTERVAL|GITHUB_TOKEN|ASSET_SHA256` + `parse_sha256_pin`. Pemicu: container user mencetak `dashboard update failed … error sending request` (jaringan, tak ada retry).
- Test: 8 unit `ui::tests` (GitHub palsu lewat axum: unduh+cache+up-to-date, digest salah, pin sebelum/sesudah unduh, token, cache melanggar pin, rantai error, backoff, jitter) + `sha256_pin_is_empty_or_64_hex`. Loop `update_loop` sendiri tak punya test (bagian murninya ya).

### 2026-11-24 — Fase 4: `/app/metrics`, rilis (Docker + GitHub Actions)
- `src/sysmetrics.rs` (+`build.rs` untuk versi rustc), route `/app/metrics` (tanpa device, di balik auth), SIGTERM, feature `bundled`, profil release (thin LTO, strip), `Dockerfile`, `.dockerignore`, `ci.yml`, `release.yml`, README (bagian Docker/Rilis). Versi → `0.1.0-rc.1`.
- Test: 6 unit `sysmetrics`, HTTP `app_metrics_reports_devices_and_system`, `app_metrics_honours_base_path_and_needs_no_device`. Docker: build dari source sukses, smoke test OK. Belum diuji: workflow di GitHub, image arm64.

### 2026-11-24 — Fase 4: forward terjadwal
- `message::validate_scheduled_forward`, `ForwardRequest` (+`message_id`, `Clone`, `Serialize`), handler forward memakai `Payload` dan `routes::send::schedule`, arm `"forward"` di `DeviceBackend`, `send::dry_run_ok`. Test: HTTP `forward_can_be_scheduled_after_the_storage_checks`, unit round-trip payload forward. Belum diuji dengan akun live.

### 2026-11-24 — Fase 4: scheduler (`/send/schedules*`, jadwal pada semua `/send/*`)
- Bagian 1 (`973fc0f`): `usecase/schedule_time.rs` (opsi + `next_occurrence`, port GOWA, test DST/bulanan/mingguan), `storage/schedule.rs` + migrasi `000004_scheduled_sends` (claim berlease, pin id, transisi status terjaga).
- Bagian 2: `usecase/schedule.rs` (`ScheduleService`: create/list/get/pause/resume/cancel; `Worker<Backend>`), `schedule_dispatch.rs` (`DeviceBackend` + klasifikasi `Permanent`/`Transient`), task-local `DRY_RUN`/`PINNED` di `send.rs`, `SendResponse` + `schedule_id`/`scheduled_at`/`next_run_at`, derive `Clone`+`Serialize` pada request kirim, extractor `Payload.schedule`, handler `/send/*` bercabang ke `schedule(...)`, route `/send/schedules*`, `AppState.scheduler`, worker dijalankan di `server.rs`.
- Test: 15 unit mesin status (kirim sekali, berulang+limit, retry id sama, kehabisan percobaan, permanen, device offline, `end_at`, pemulihan, secret poll, pause/resume/cancel, resume job terlambat, media, GC, list), 6 storage, 8 waktu, 2 dispatch, + HTTP `scheduling_a_send_validates_then_stores_without_a_session`, `scheduling_accepts_forms_with_repeated_weekdays_and_uploads`. Belum diuji dengan akun live (cek: jadwalkan teks 2 menit ke depan → terkirim; harian; matikan server di antara → pulih tanpa duplikat; gambar terjadwal; pause/resume/cancel).

### 2026-11-24 — Fase 4: newsletter live-updates + `newsletter.message`
- `device/live_updates.rs` (`LiveUpdates`, loop renew, fungsi murni `next_renew_delay`/`backoff`/`retry_delay`), `usecase::newsletter::live_updates_*`, route GET/POST/DELETE, `events::newsletter_message_envelope`, handler `Event::NewsletterLiveUpdate`. Test: golden `newsletter_message_event`, unit delay/backoff/state, `newsletter_live_updates_contract`. Catatan: link test sempat gagal `ld … signal 9` (kehabisan memori) — ulang dengan `cargo test -j 1`. Belum diuji dengan akun live (cek: subscribe saluran ikutan → reaksi/forward berubah → webhook; renew tiap ~72 dtk di log; unsubscribe).

### 2026-11-24 — Fase 4: `/newsletter/*` (bagian 1)
- `usecase/newsletter.rs`, `http/routes/newsletter.rs`; `user::newsletter_value` diekstrak dari `my_newsletters` agar dipakai bersama. Test: `newsletter_contract` (validasi, 500 int, 401), unit `id_validation_messages`, `query_ints_like_fiber`. Belum diuji dengan akun live (cek: info via id & invite, messages, download media saluran, follow/unfollow).

### 2026-11-24 — Checklist uji manual
- `docs/MANUAL-TEST.md`: persiapan (2 akun, grup test, webhook.site), 9 bagian berurutan (pair, chat storage, kirim, webhook masuk, `/message/*`, `/group/*`, `/user/*`, event lain, multi-device/logout) + tabel temuan. Belum dijalankan.

### 2026-11-24 — Fase 3: `device.reachout_timelock` + error 463
- `device/acks.rs` (`AckBook`) + `Event::ServerAck` di `processor.rs`; `deliver` menunggu ack; `nack_error`. `Event::ReachoutTimelockUpdate` → webhook `device.reachout_timelock` + hub WS. Test: unit `AckBook` (3), `nack_463_is_reachout_timelock`, golden `device_reachout_timelock`. Belum diuji dengan akun live (cek: kirim ke nomor yang belum pernah chat dengan akun terbatasi → 429; kirim normal tidak jadi lambat).

### 2026-11-24 — Fase 3: `label.edit`, `label.association`
- `events::label_edit_envelope` (`LabelEditView`), `label_association_envelope`; handler `LabelEditUpdate`/`LabelAssociationUpdate` di `processor.rs`. Test: golden `label_events` (contoh dokumen + sparse + LID). Belum diuji dengan akun live (cek: buat/ubah label & beri label ke chat di WhatsApp Business).

### 2026-11-24 — Fase 3: `message.deleted`
- `events::message_deleted_envelope` + `DeletedView`; handler `Event::DeleteMessageForMeUpdate` di `processor.rs` (hapus baris + webhook). Test: golden `message_deleted_event` (+ media/LID). Belum diuji dengan akun live (cek: "hapus untuk saya" dari HP → webhook + pesan hilang dari `/chat/{jid}/messages`).

### 2026-11-24 — Fase 3: presence on connect + pulse
- `config.rs`: `WHATSAPP_PRESENCE_ON_CONNECT|PULSE_ENABLED|PULSE_INTERVAL|PULSE_DURATION` + `parse_go_duration`; `device/presence.rs` (`send_on_connect`, `PulseClock`, `start_pulse`), dipanggil dari `processor` (Connected) dan `server.rs`. Test: `on_connect_setting`, `pulse_clock_respects_interval_and_in_flight`, `go_durations`. Belum diuji dengan akun live (cek: `presence-on-connect=available` lalu subscribe kontak → webhook `presence`/`chat_presence` muncul).

### 2026-11-24 — Fase 3: event `presence`
- `events::presence_envelope`, handler `Event::Presence` di `processor.rs` (+ `EventKind::Presence`). Test: golden `presence_events` (dua contoh dokumen + LID). Belum diuji dengan akun live (cek: subscribe kontak → buka/tutup WhatsApp di HP kontak).

### 2026-11-24 — Fase 3: auto reply, auto mark read
- `WHATSAPP_AUTO_REPLY` dan `WHATSAPP_AUTO_MARK_READ` mengalir config → `DeviceOptions` → `MediaSettings`; handler di `processor.rs`. Doc-comment `add_session_id` yang tersangkut di atas fungsi lain dirapikan. Test: unit `typed_text_detection`. Belum diuji dengan akun live (cek: kirim teks ke akun → balasan otomatis + centang biru; grup tidak dibalas).

### 2026-11-24 — Fase 3: `/call/reject`, `call.offer`, auto-reject
- `usecase/call.rs`, `http/routes/call.rs`; `events::call_offer_envelope`; `device/processor.rs::incoming_call` (+ `EventKind::IncomingCall`); `auto_reject_call` mengalir config → `DeviceOptions` → `MediaSettings`.
- Test: golden `call_offer_events` (dua contoh dari `webhook-payload.md`), `call_reject_contract`. Belum diuji dengan akun live (cek: telepon masuk → webhook; `auto_rejected:true` saat flag aktif; `POST /call/reject` sebelum diangkat).

### 2026-11-24 — Fase 3: `/user/my/newsletters`, `/user/business-profile`
- `usecase/user.rs`: `my_newsletters`, `newsletter_json`, `business_profile`, `business_profile_json`, `hhmm`. Test: `user_business_and_newsletters_contract`, unit `business_profile_shape`, `newsletter_shape`. Belum diuji dengan akun live (cek: akun yang mengikuti saluran; nomor akun bisnis vs bukan).

### 2026-11-24 — Fase 3: `/send/poll`
- `usecase/send_media.rs`: `validate_poll` (pesan ozzo GOWA), `poll_message`, `send_poll`. Test: `send_poll_contract`, unit `poll_message_shape`. Belum diuji dengan akun live (cek: poll muncul di HP, pilih jawaban, duration/expiry).

### 2026-11-24 — Fase 3: `/send/sticker`, `/send/presence`, `/send/chat-presence`
- `usecase/send_media.rs`: `send_sticker`, `send_presence`, `send_chat_presence`; `media/image.rs`: `webp_info`, `sticker_png`, `png_to_webp_lossless`; `media/ffmpeg.rs`: `png_to_webp`. Route di `http/routes/send.rs`.
- Test: `send_sticker_contract`, `send_presence_contract`, unit `webp_header_info`, `sticker_png_fits_512`, `sticker_webp` (ffmpeg nyata bila ada). Belum diuji dengan akun live (cek: sticker statis/GIF/WebP animasi sampai di HP, indikator mengetik muncul). Field jadwal diabaikan → Fase 4.

### 2026-11-24 — Fase 3: event grup (`GroupUpdate`)
- `events/mod.rs`: `group_participants_envelope`, `group_info_envelope` (`name_set_by` utamakan PN, kosong bila tak diketahui), `group_joined_envelope`. `device/processor.rs`: `group_update` (+ `EventKind::GroupUpdate`). `storage::ChatStore::rename_chat`.
- Test: golden dari `webhook-payload.md` (join/leave/promote/demote/name change; LID di-resolve), bentuk `group.joined`, `rename_chat`. Belum diuji dengan akun live (cek: ganti nama grup dari HP lain → webhook `group.info` + `GET /chats` ikut berubah).

### 2026-11-24 — Fase 3: `/user/presence/subscribe`, `/user/avatar`
- `usecase/user.rs`: `subscribe_presence` (`presence().subscribe`), `avatar` (`pictures().lookup`; `Fetched` + `combine` murni untuk klasifikasi/fallback), `change_avatar`. Route di `http/routes/user.rs`.
- Test: `presence_subscribe_validates_then_needs_login`, `avatar_endpoints_validate_then_need_login`, unit `avatar_*`/`community_fallback_*`. Belum diuji dengan akun live (cek: avatar kontak tanpa foto → 404, foto disembunyikan → 403, ganti avatar sendiri).

### 2026-11-24 — Fase 3: `/user/my/privacy|contacts|contacts/detailed`, `/user/pushname`
- `usecase/user.rs`: `my_privacy` (`fetch_privacy_settings`), `change_push_name` (`profile().set_push_name`), `my_contacts` (nama via `names::preferred_contact_name`), `my_contacts_detailed` (`person_contacts` murni: server pn/lid, tanpa bot, satu baris per user, urut JID). `storage::ChatStore::all_contacts`.
- Test: `user_profile_endpoints_require_login` (401 + body rusak → 500), unit `person_contacts_*`, `privacy_values_*`, `all_contacts_sorted_and_device_scoped`. Belum diuji dengan akun live.

### 2026-11-24 — Backfill nama (pola zapfast)
- `device/backfill.rs`: `fill_group_names` (generik atas trait `GroupNames`, dites dengan fake: batch, backoff lalu menyerah, tidak menimpa nama yang terisi di sela, berhenti saat device pergi), `kick_group_names`/`note_group_seen`, `resync_contacts` + marker. `storage/chat.rs`: `group_chats`, `rename_chat_if`. `ingest::placeholder_group_name` dipakai bersama `chat_name`.
- Field baru `DeviceInstance`: `group_names_running`, `contacts_resyncing`, `seen_groups`. Belum diuji dengan akun live: pastikan setelah connect, `GET /chats` menampilkan nama grup asli dan `contacts` terisi (log `contacts replayed from the phone`).
- Belum: event `GroupUpdate` (rename grup oleh orang lain) belum mengubah nama chat; peta LID→nomor dari `ContactUpdate`/`sender_alt` saat ingest (zapfast `learn_pair`) belum diadaptasi; `first_name` sudah tersimpan di `contacts`.

### 2026-11-24 — Fase 3: `/user/my/groups`
- `usecase/group.rs`: `my_groups` (list_participating → fetch_metadata_batch per 200 id), `group_info_values` (dipakai bersama `info`: resolve LID→PN lalu satu query kontak untuk semua grup), `truncated_group_json`; `ParticipantCount` ditambah ke JSON `GroupInfo`. Route di `http/routes/user.rs`.
- Test: `user_my_groups_requires_login`; unit test `group_info` memeriksa `ParticipantCount`. Belum diuji dengan akun live.

### 2026-11-23 — Fase 3: `/group/*`
- `usecase/group.rs` + `http/routes/group.rs`: 19 route (create, join-with-link, info-from-link, info, leave, participants
  + export CSV, add/remove/promote/demote, participant-requests + approve/reject, photo, name, locked, announce, topic,
  invite-link). Validasi gaya ozzo (`participants: (1: cannot be blank.).`, `name: the length must be between 1 and 25.`).
- `media/image.rs`: `validate_group_photo` dan `group_photo` (crop persegi, 640px, JPEG q80). CSV export meniru
  `spreadsheetSafeCell` + quoting `encoding/csv`. `usecase::chat::{ozzo, required}` dibuka `pub(crate)`.
- Test: `group_validation_then_login`, `group_listing_endpoints_reject_empty_id_before_login`, `group_photo_validation`,
  plus unit test (CSV, sel formula, bool form, foto, bentuk JSON `GroupInfo`). Belum diuji dengan akun live.

### 2026-11-23 — Fase 3: `/message/{id}/*`
- `usecase/message.rs` + `http/routes/message.rs`: reaction (key ala `BuildMessageKey`), revoke (sender/admin dari salinan
  tersimpan, lalu hapus lokal), delete-for-me & star/unstar (app state), update (teks, caption image/document, link
  preview; edit dicerminkan ke storage via `ingest::store_own_edit`), read (grup butuh pengirim tersimpan), played
  (hanya audio masuk), forward (CDN blob lama, re-upload bila gagal/`force_reupload`, timer chat tersimpan), download
  (`statics/media/<phone>/<tanggal>/<unix>-<uuid><ext>` + `file_url`).
- `send_media.rs`: `link_preview_message` dan `upload` dibuka untuk dipakai ulang.
- Contract test: validasi semua endpoint, 401 sebelum login, body rusak → 500, forward cek storage dulu.

### 2026-11-23 — Fase 3: `/chats`, `/chat/{jid}/*`
- `usecase/chat.rs` + `http/routes/chat.rs`: list chats (filter search/has_media/archived, pagination total terfilter),
  messages (filter waktu RFC3339, media_only, is_from_me, search; total = semua pesan chat; chat belum tersimpan → kosong),
  pin/unpin & archive (app-state `chat_actions`), disappearing (1:1 protocol message, grup `set_ephemeral`),
  history on-demand (`fetch_message_history` dari pesan tertua). Validasi ozzo + body/query ala Fiber.
- `storage/chat.rs`: tabel `contacts` (+ `oldest_message`), ingest mengisi dari push name, verified name,
  `ContactUpdate`, push name history sync. `usecase/names.rs`: resolver nama chat/sender; webhook
  `sender_display_name` kini memakai kontak tersimpan (gap lama ditutup).
- Contract test: `chats_list_contract`, `chat_messages_contract`, `chat_actions_validate_then_need_login`.

### 2026-11-23 — Fase 3: chat storage
- `storage/chat.rs`: tabel `chats`, `messages`, `message_reactions`, `message_edits` (migrasi `000002`), upsert ala GOWA
  (replay tidak menghapus `context_metadata`; pesan terkirim tidak menimpa edit), list/count/search + reaksi, delete cascade,
  `delete_device_data`.
- `wa/message.rs`: port `ExtractMessageTextFromProto` (tanpa pesan bisnis), `ExtractMediaInfo`, `GenerateMediaFilename`,
  `ExtractContextMetadata`, `ExtractEphemeralExpiration`, `ExtractPhoneFromVCard`, ringkasan kontak/lokasi, revoke/edit/reaction.
- `device/ingest.rs`: `CreateMessage` (nama chat, timer, arsip), reaksi, revoke (author/admin grup/akun sendiri), edit (author check,
  stub hanya untuk edit sendiri), pesan terkirim, history sync (bootstrap/recent/on-demand + push name), `ArchiveUpdate`.
- Processor menyimpan sebelum webhook; `Resolver::is_group_admin` (fetch metadata grup). Purge device menghapus partisi slot + JID
  (kecuali JID dipakai slot lain). `DeviceManager::bootstrap` kini menerima `Db`.
- Reply (`merge_reply`) dan default timer `/send/message` membaca chat storage; `device/recent.rs` dihapus.
- Smoke: server start di direktori kosong → semua tabel termigrasi. Belum diuji dengan akun live.

### 2026-11-23 — WebSocket `/ws`
- `device/hub.rs` + `http/routes/ws.rs`: `{code,message,result}`; `FETCH_DEVICES` → `LIST_DEVICES`; event `LOGIN_SUCCESS`,
  `DEVICE_LOGGED_OUT` (lokal & remote), `DEVICE_REMOVED`, `DEVICE_TEMPORARY_BAN`, `DEVICE_STREAM_REPLACED`,
  `DEVICE_WEBHOOK_CONFIG_UPDATED`. Belum: `PASSKEY_*`, `DEVICE_REACHOUT_TIMELOCK`, cek origin browser (`CROSS_SITE_REQUEST_BLOCKED`, menyusul 2026-12-17).
- Test integrasi WS dengan server + tokio-tungstenite. Diverifikasi di headless Chrome: indikator live updates hijau.
- Uji manual user: pair 2 akun + kirim pesan via gowa-ui berhasil.
- Catatan: disk sempat penuh di tengah sesi (build gagal); sudah dibereskan user.

### 2026-11-23 — gowa-ui
- `src/ui.rs`: unduh `gowa-ui.html` (release latest `aldinokemal/gowa-ui`, cek digest), cache, sajikan di `/`; fallback HTML bila belum ada.
  Flag `APP_UI_ENABLED`, `APP_UI_AUTO_UPDATE`, `APP_UI_REPO`, `APP_UI_ASSET_NAME`. Belum: update berkala, pin SHA, `/ws`.
- `/app/info` menambah `max_file_size|max_video_size|max_image_size` (dibaca UI).
- Diverifikasi live: UI v1.9.0 terunduh (sha cocok), dirender headless Chrome, terhubung dan menampilkan device.

### 2026-11-23 — Fase 2 (M2) kode selesai
- 2a (`c913bab`): `storage/` (diesel + migrasi), registry device, `/devices/*` lengkap, webhook per device
  (aturan fallback GOWA), restore semua slot saat start; diuji live (2 slot, restart).
- 2b: `media/` (gambar: thumbnail/compress/HD; ffmpeg: thumbnail video, transcode, Opus PTT, waveform; fetch URL anti-SSRF;
  link preview og-tags; MIME), `/send/image|file|video|audio|contact|location|link`, ekstraktor JSON/form/multipart,
  `/user/check`, `/user/info`, webhook media (auto-download ke `statics/media/` atau `{url}`), kontak, lokasi,
  `chat_presence`, `device.temporary_ban`. Golden test baru untuk semua contoh tersebut di dokumen GOWA.

### 2026-11-23 — Fase 1 (M1) kode selesai
- `wa/`: port `SanitizePhone`/`ParseJID` GOWA, helper proto (`text`, `caption`, `context_info`, builder `extendedTextMessage`).
- `webhook/`: dispatcher multi URL, HMAC `X-Hub-Signature-256`, filter event (case-insensitive), ignore JIDs (`@suffix`), retry 5x backoff 1s→8s, timeout 10s.
- `events/`: payload `message`, `message.reaction|revoked|edited`, `message.ack` (+ aturan forward receipt), `device.logged_out`; LID→PN, rewrite `@lid` di body. Golden test membaca contoh JSON langsung dari `docs/upstream/webhook-payload.md`.
- `device/`: `DeviceManager` (bootstrap dari disk, resolve id/JID/default), `DeviceInstance` (start/stop bot, wipe session, logout), event pump.
- `usecase/`: login QR (PNG 512px, auto-hapus), login-with-code, logout, reconnect; `send_text` lengkap dengan validasi gaya ozzo, `MustLogin`, cek `is_on_whatsapp`, mentions + `@everyone`, reply, forwarded, duration.
- `http/`: `/health` teks di root, `/statics` tanpa auth, auth 401 teks polos ala Fiber, device scope, CORS, semua `/app/*`, `/send/message` (JSON/form).
- `docs/error-codes.md` dibuat; SPEC diperbarui (modul `usecase`/`error`, aturan auth/health/statics).

### 2026-11-23 — Fase 0 scaffold
- Analisa kelayakan GOWA vs whatsapp-rust vs zapfast → feasible.
- Tulis `docs/SPEC.md`, `docs/PLAN.md`, `docs/HANDOFF.md`; snapshot kontrak GOWA ke `docs/upstream/`.
- `git init`; scaffold crate: `config`, `http`, modul placeholder.
