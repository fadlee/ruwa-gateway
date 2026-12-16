# Snapshot kontrak upstream WAHA

Salinan dokumen WAHA (WhatsApp HTTP API) yang dipakai sebagai acuan kompatibilitas mode `ruwa waha`
dan fixture test. Jangan diedit manual; perbarui dengan menyalin ulang dari upstream lalu catat versi baru di sini.

| File | Sumber |
|---|---|
| `openapi.json` | `https://waha.devlike.pro/swagger/openapi.json` (diformat ulang `indent=2`; memuat `paths` dan `webhooks`) |
| `waha.env.example` | `.env.example` |

- WAHA: `devlikeapro/waha` @ `2026.11.1` (`985aa2de9cadd2eb9320418b669da98ed69fba30`, diambil 2026-12-16)
- `info.version` di `openapi.json` = `2026.11.1`
- Engine acuan untuk pemetaan event/pesan: **GOWS** (`src/core/engines/gows/`, berbasis whatsmeow)
