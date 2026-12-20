package com.ruwa.gateway

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                RuwaApp()
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun RuwaApp() {
    val context = LocalContext.current
    val uiState by RuwaState.state.collectAsStateWithLifecycle()
    var config by remember { mutableStateOf(RuwaConfigStore.load(context)) }
    var portText by remember { mutableStateOf(config.port.toString()) }
    var selectedTab by remember { mutableIntStateOf(0) }

    val notifLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { /* Service runs either way; notification requires permission on API 33+. */ }

    fun ensureNotificationPermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }

    fun saveCurrentConfig(): RuwaConfig? {
        val parsedPort = portText.toIntOrNull()
        if (parsedPort == null || parsedPort !in 1..65535) {
            Toast.makeText(context, "Invalid port (1–65535)", Toast.LENGTH_SHORT).show()
            return null
        }
        val updated = config.copy(port = parsedPort)
        config = updated
        RuwaConfigStore.save(context, updated)
        return updated
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Ruwa Gateway", fontWeight = FontWeight.SemiBold) }
            )
        }
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
        ) {
            TabRow(selectedTabIndex = selectedTab) {
                Tab(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    text = { Text("Control") }
                )
                Tab(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    text = { Text("Config") }
                )
                Tab(
                    selected = selectedTab == 2,
                    onClick = { selectedTab = 2 },
                    text = { Text("Logs (${uiState.logs.size})") }
                )
            }

            when (selectedTab) {
                0 -> ControlTab(
                    uiState = uiState,
                    config = config,
                    onStart = {
                        saveCurrentConfig() ?: return@ControlTab
                        ensureNotificationPermission()
                        RuwaService.start(context)
                    },
                    onStop = { RuwaService.stop(context) },
                    onRestart = {
                        saveCurrentConfig() ?: return@ControlTab
                        ensureNotificationPermission()
                        RuwaService.restart(context)
                    },
                    onOpenBrowser = { url ->
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                    },
                    onRequestBatteryExemption = {
                        requestIgnoreBatteryOptimization(context)
                    },
                )

                1 -> ConfigTab(
                    config = config,
                    portText = portText,
                    onConfigChange = { config = it },
                    onPortTextChange = { portText = it },
                    onSave = {
                        if (saveCurrentConfig() != null) {
                            Toast.makeText(context, "Saved. Restart server to apply.", Toast.LENGTH_SHORT).show()
                        }
                    },
                )

                2 -> LogsTab(
                    logs = uiState.logs,
                    onClear = { RuwaState.clearLogs() },
                )
            }
        }
    }
}

@Composable
private fun ControlTab(
    uiState: RuwaUiState,
    config: RuwaConfig,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onRestart: () -> Unit,
    onOpenBrowser: (String) -> Unit,
    onRequestBatteryExemption: () -> Unit,
) {
    val isRunning = uiState.status == ServerStatus.RUNNING || uiState.status == ServerStatus.STARTING
    val statusColor = when (uiState.status) {
        ServerStatus.RUNNING -> Color(0xFF1B873F)
        ServerStatus.STARTING -> Color(0xFFB7791F)
        ServerStatus.ERROR -> Color(0xFFC53030)
        ServerStatus.STOPPED -> Color(0xFF6B7280)
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text("Status", style = MaterialTheme.typography.labelMedium)
                Text(
                    text = uiState.status.name,
                    style = MaterialTheme.typography.headlineSmall,
                    color = statusColor,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = "Mode: ${config.mode.label} • Endpoint: ${uiState.activeUrl ?: config.localUrl}",
                    style = MaterialTheme.typography.bodyMedium,
                )
                uiState.lastError?.let { err ->
                    Text(
                        text = err,
                        color = Color(0xFFC53030),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (!isRunning) {
                Button(
                    onClick = onStart,
                    modifier = Modifier.weight(1f),
                ) {
                    Text("Start")
                }
            } else {
                Button(
                    onClick = onStop,
                    colors = ButtonDefaults.buttonColors(containerColor = Color(0xFFC53030)),
                    modifier = Modifier.weight(1f),
                ) {
                    Text("Stop")
                }
                OutlinedButton(
                    onClick = onRestart,
                    modifier = Modifier.weight(1f),
                ) {
                    Text("Restart")
                }
            }
        }

        if (uiState.status == ServerStatus.RUNNING) {
            OutlinedButton(
                onClick = { onOpenBrowser(uiState.activeUrl ?: config.localUrl) },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Open Web UI (${uiState.activeUrl ?: config.localUrl})")
            }
        }

        OutlinedButton(
            onClick = onRequestBatteryExemption,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Allow Background (Disable Battery Optimization)")
        }
    }
}

@Composable
private fun ConfigTab(
    config: RuwaConfig,
    portText: String,
    onConfigChange: (RuwaConfig) -> Unit,
    onPortTextChange: (String) -> Unit,
    onSave: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Mode", style = MaterialTheme.typography.labelLarge)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            RuwaMode.entries.forEach { mode ->
                FilterChip(
                    selected = config.mode == mode,
                    onClick = { onConfigChange(config.copy(mode = mode)) },
                    label = { Text(mode.label) },
                )
            }
        }

        OutlinedTextField(
            value = config.host,
            onValueChange = { onConfigChange(config.copy(host = it)) },
            label = { Text("Host") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )

        OutlinedTextField(
            value = portText,
            onValueChange = onPortTextChange,
            label = { Text("Port") },
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            modifier = Modifier.fillMaxWidth(),
        )

        SwitchRow(
            label = "Debug logging",
            checked = config.debug,
            onCheckedChange = { onConfigChange(config.copy(debug = it)) },
        )

        SwitchRow(
            label = "Keep CPU WakeLock while running",
            checked = config.keepWakeLock,
            onCheckedChange = { onConfigChange(config.copy(keepWakeLock = it)) },
        )

        if (config.mode == RuwaMode.GOWA) {
            OutlinedTextField(
                value = config.basicAuth,
                onValueChange = { onConfigChange(config.copy(basicAuth = it)) },
                label = { Text("Basic Auth (user:pass,comma-separated)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            SwitchRow(
                label = "Allow unauthenticated (non-loopback bind)",
                checked = config.allowUnauthenticated,
                onCheckedChange = { onConfigChange(config.copy(allowUnauthenticated = it)) },
            )
            OutlinedTextField(
                value = config.webhookUrl,
                onValueChange = { onConfigChange(config.copy(webhookUrl = it)) },
                label = { Text("Webhook URL") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = config.webhookSecret,
                onValueChange = { onConfigChange(config.copy(webhookSecret = it)) },
                label = { Text("Webhook Secret") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        } else {
            OutlinedTextField(
                value = config.wahaApiKey,
                onValueChange = { onConfigChange(config.copy(wahaApiKey = it)) },
                label = { Text("API Key") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            SwitchRow(
                label = "No API Key",
                checked = config.wahaNoApiKey,
                onCheckedChange = { onConfigChange(config.copy(wahaNoApiKey = it)) },
            )
            OutlinedTextField(
                value = config.wahaHookUrl,
                onValueChange = { onConfigChange(config.copy(wahaHookUrl = it)) },
                label = { Text("Hook URL") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = config.wahaHookHmacKey,
                onValueChange = { onConfigChange(config.copy(wahaHookHmacKey = it)) },
                label = { Text("Hook HMAC Key") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = config.wahaLogLevel,
                onValueChange = { onConfigChange(config.copy(wahaLogLevel = it)) },
                label = { Text("Log Level (error/warn/info/debug)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }

        Spacer(Modifier.height(4.dp))
        Button(
            onClick = onSave,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Save Config")
        }
    }
}

@Composable
private fun LogsTab(
    logs: List<String>,
    onClear: () -> Unit,
) {
    val listState = rememberLazyListState()

    LaunchedEffect(logs.size) {
        if (logs.isNotEmpty()) {
            listState.animateScrollToItem(logs.lastIndex)
        }
    }

    Column(modifier = Modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.End,
        ) {
            TextButton(onClick = onClear) {
                Text("Clear Logs")
            }
        }
        LazyColumn(
            state = listState,
            modifier = Modifier
                .fillMaxSize()
                .background(Color(0xFF111827))
                .padding(8.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            items(logs) { line ->
                Text(
                    text = line,
                    color = Color(0xFFE5E7EB),
                    fontFamily = FontFamily.Monospace,
                    fontSize = 11.sp,
                    lineHeight = 14.sp,
                )
            }
        }
    }
}

@Composable
private fun SwitchRow(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}

@SuppressLint("BatteryLife")
private fun requestIgnoreBatteryOptimization(context: android.content.Context) {
    val pm = context.getSystemService(android.content.Context.POWER_SERVICE) as PowerManager
    if (pm.isIgnoringBatteryOptimizations(context.packageName)) {
        Toast.makeText(context, "Already excluded from battery optimization", Toast.LENGTH_SHORT).show()
        return
    }
    val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
        data = Uri.parse("package:${context.packageName}")
    }
    context.startActivity(intent)
}
