package com.ruwa.gateway

import android.content.Context

enum class RuwaMode(val cliArg: String, val label: String) {
    GOWA("gowa", "GOWA"),
    WAHA("waha", "WAHA");

    companion object {
        fun fromName(value: String?): RuwaMode =
            entries.firstOrNull { it.name.equals(value, ignoreCase = true) } ?: GOWA
    }
}

data class RuwaConfig(
    val mode: RuwaMode = RuwaMode.GOWA,
    val host: String = "0.0.0.0",
    val port: Int = 3000,
    val debug: Boolean = false,
    val keepWakeLock: Boolean = true,
    // GOWA-specific
    val basicAuth: String = "",
    val allowUnauthenticated: Boolean = true,
    val webhookUrl: String = "",
    val webhookSecret: String = "",
    // WAHA-specific
    val wahaApiKey: String = "",
    val wahaNoApiKey: Boolean = true,
    val wahaHookUrl: String = "",
    val wahaHookHmacKey: String = "",
    val wahaLogLevel: String = "info",
) {
    val localUrl: String
        get() {
            val displayHost = if (host == "0.0.0.0" || host == "::") "127.0.0.1" else host
            return "http://$displayHost:$port"
        }

    fun toArgs(): List<String> = when (mode) {
        RuwaMode.GOWA -> buildList {
            add(mode.cliArg)
            add("--host"); add(host.ifBlank { "0.0.0.0" })
            add("--port"); add(port.toString())
            if (debug) add("--debug=true")
            if (basicAuth.isNotBlank()) {
                add("--basic-auth"); add(basicAuth.trim())
            }
            if (allowUnauthenticated) add("--allow-unauthenticated=true")
            if (webhookUrl.isNotBlank()) {
                add("--webhook"); add(webhookUrl.trim())
            }
            if (webhookSecret.isNotBlank()) {
                add("--webhook-secret"); add(webhookSecret.trim())
            }
        }

        RuwaMode.WAHA -> buildList {
            add(mode.cliArg)
            add("--host"); add(host.ifBlank { "0.0.0.0" })
            add("--port"); add(port.toString())
            if (wahaApiKey.isNotBlank()) {
                add("--api-key"); add(wahaApiKey.trim())
            }
            if (wahaNoApiKey) add("--no-api-key=true")
            if (wahaHookUrl.isNotBlank()) {
                add("--hook-url"); add(wahaHookUrl.trim())
            }
            if (wahaHookHmacKey.isNotBlank()) {
                add("--hook-hmac-key"); add(wahaHookHmacKey.trim())
            }
            add("--log-level"); add(if (debug) "debug" else wahaLogLevel.ifBlank { "info" })
        }
    }
}

object RuwaConfigStore {
    private const val PREFS = "ruwa_config"

    fun load(context: Context): RuwaConfig {
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return RuwaConfig(
            mode = RuwaMode.fromName(p.getString("mode", RuwaMode.GOWA.name)),
            host = p.getString("host", "0.0.0.0") ?: "0.0.0.0",
            port = p.getInt("port", 3000),
            debug = p.getBoolean("debug", false),
            keepWakeLock = p.getBoolean("keepWakeLock", true),
            basicAuth = p.getString("basicAuth", "") ?: "",
            allowUnauthenticated = p.getBoolean("allowUnauthenticated", true),
            webhookUrl = p.getString("webhookUrl", "") ?: "",
            webhookSecret = p.getString("webhookSecret", "") ?: "",
            wahaApiKey = p.getString("wahaApiKey", "") ?: "",
            wahaNoApiKey = p.getBoolean("wahaNoApiKey", true),
            wahaHookUrl = p.getString("wahaHookUrl", "") ?: "",
            wahaHookHmacKey = p.getString("wahaHookHmacKey", "") ?: "",
            wahaLogLevel = p.getString("wahaLogLevel", "info") ?: "info",
        )
    }

    fun save(context: Context, config: RuwaConfig) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("mode", config.mode.name)
            .putString("host", config.host)
            .putInt("port", config.port)
            .putBoolean("debug", config.debug)
            .putBoolean("keepWakeLock", config.keepWakeLock)
            .putString("basicAuth", config.basicAuth)
            .putBoolean("allowUnauthenticated", config.allowUnauthenticated)
            .putString("webhookUrl", config.webhookUrl)
            .putString("webhookSecret", config.webhookSecret)
            .putString("wahaApiKey", config.wahaApiKey)
            .putBoolean("wahaNoApiKey", config.wahaNoApiKey)
            .putString("wahaHookUrl", config.wahaHookUrl)
            .putString("wahaHookHmacKey", config.wahaHookHmacKey)
            .putString("wahaLogLevel", config.wahaLogLevel)
            .apply()
    }
}
