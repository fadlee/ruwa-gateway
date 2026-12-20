package com.ruwa.gateway

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

enum class ServerStatus {
    STOPPED,
    STARTING,
    RUNNING,
    ERROR,
}

data class RuwaUiState(
    val status: ServerStatus = ServerStatus.STOPPED,
    val activeUrl: String? = null,
    val lastError: String? = null,
    val logs: List<String> = emptyList(),
)

object RuwaState {
    private const val MAX_LOGS = 300
    private val timeFmt = SimpleDateFormat("HH:mm:ss", Locale.US)

    private val _state = MutableStateFlow(RuwaUiState())
    val state: StateFlow<RuwaUiState> = _state.asStateFlow()

    fun setStatus(status: ServerStatus, activeUrl: String? = null, error: String? = null) {
        _state.update {
            it.copy(
                status = status,
                activeUrl = activeUrl ?: if (status == ServerStatus.STOPPED) null else it.activeUrl,
                lastError = error,
            )
        }
    }

    fun appendLog(line: String) {
        val stamped = "[${timeFmt.format(Date())}] $line"
        _state.update { current ->
            val next = if (current.logs.size >= MAX_LOGS) {
                current.logs.drop(current.logs.size - MAX_LOGS + 1) + stamped
            } else {
                current.logs + stamped
            }
            current.copy(logs = next)
        }
    }

    fun clearLogs() {
        _state.update { it.copy(logs = emptyList()) }
    }
}
