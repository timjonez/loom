package dev.loom.remote.ui.screens

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import dev.loom.remote.container
import dev.loom.remote.data.Endpoint
import dev.loom.remote.data.PairingLink
import dev.loom.remote.data.RemoteException
import dev.loom.remote.data.shortFingerprint
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.ConfirmDialog
import dev.loom.remote.ui.components.LoomMark
import dev.loom.remote.ui.components.codeText
import kotlinx.coroutines.launch

private enum class PairMode { Welcome, Scan, Manual }

/**
 * Pairs the phone with a Loom desktop: shown until the first one is paired,
 * and when adding another. [onCancel] is set when there's a computer to go back to.
 */
@Composable
fun PairScreen(onCancel: (() -> Unit)? = null) {
    val context = LocalContext.current
    val container = context.container
    val scope = rememberCoroutineScope()
    var mode by rememberSaveable { mutableStateOf(PairMode.Welcome) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val deviceName = remember { "${Build.MANUFACTURER.replaceFirstChar { it.uppercase() }} ${Build.MODEL}".trim() }

    fun pair(endpoint: Endpoint, code: String) {
        busy = true
        error = null
        scope.launch {
            try {
                val cfg = container.client.pair(endpoint, code, deviceName)
                container.onPaired(cfg)
            } catch (e: RemoteException) {
                error = e.message
                mode = PairMode.Welcome
            } finally {
                busy = false
            }
        }
    }

    val cameraPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) mode = PairMode.Scan else error = "Camera access is needed to scan. You can enter the code by hand instead."
    }

    BackHandler(enabled = !busy && mode != PairMode.Welcome) { mode = PairMode.Welcome }
    BackHandler(enabled = !busy && mode == PairMode.Welcome && onCancel != null) { onCancel?.invoke() }

    CenteredColumn(Modifier.safeDrawingPadding()) {
        when {
            busy -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    CircularProgressIndicator()
                    Spacer(Modifier.height(12.dp))
                    Text("Pairing with Loom…")
                }
            }
            mode == PairMode.Scan -> ScanPane(
                onLink = { link -> pair(Endpoint(link.host, link.port, link.fingerprint), link.code) },
                onError = { msg ->
                    error = "Could not open the camera ($msg). You can enter the code by hand instead."
                    mode = PairMode.Welcome
                },
                onCancel = { mode = PairMode.Welcome },
            )
            mode == PairMode.Manual -> ManualPane(
                onPair = { endpoint, code -> pair(endpoint, code) },
                onCancel = { mode = PairMode.Welcome },
            )
            else -> WelcomePane(
                adding = onCancel != null,
                error = error,
                onCancel = onCancel,
                onScan = {
                    error = null
                    if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                        mode = PairMode.Scan
                    } else {
                        cameraPermission.launch(Manifest.permission.CAMERA)
                    }
                },
                onManual = {
                    error = null
                    mode = PairMode.Manual
                },
            )
        }
    }
}

@Composable
private fun WelcomePane(adding: Boolean, error: String?, onCancel: (() -> Unit)?, onScan: () -> Unit, onManual: () -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(24.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        LoomMark(Modifier.size(72.dp))
        Spacer(Modifier.height(20.dp))
        Text(
            if (adding) "Add a computer" else "Loom Remote",
            style = MaterialTheme.typography.headlineMedium,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(Modifier.height(8.dp))
        Text(
            if (adding) {
                "Pair this phone with another computer running Loom. Switch between computers from the Board's title."
            } else {
                "Answer agent questions, watch sessions and type into them from your phone, over Tailscale or your local network."
            },
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(24.dp))
        Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("On your computer", style = MaterialTheme.typography.titleSmall)
                Text("1. Open Loom → Settings → Remote Control and turn it on.", style = MaterialTheme.typography.bodyMedium)
                Text(codeText("2. Click Pair a phone (or run `loom remote pair`)."), style = MaterialTheme.typography.bodyMedium)
                Text("3. Scan the code it shows.", style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (error != null) {
            Spacer(Modifier.height(16.dp))
            Text(error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
        }
        Spacer(Modifier.height(24.dp))
        Button(onClick = onScan, modifier = Modifier.fillMaxWidth().height(52.dp)) { Text("Scan pairing code") }
        Spacer(Modifier.height(8.dp))
        OutlinedButton(onClick = onManual, modifier = Modifier.fillMaxWidth().height(52.dp)) { Text("Enter manually") }
        if (onCancel != null) {
            Spacer(Modifier.height(8.dp))
            TextButton(onClick = onCancel) { Text("Cancel") }
        }
    }
}

@Composable
private fun ScanPane(onLink: (PairingLink) -> Unit, onError: (String) -> Unit, onCancel: () -> Unit) {
    var wrongCode by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text("Scan the code in Loom's Settings", style = MaterialTheme.typography.titleMedium)
        Spacer(Modifier.height(16.dp))
        QrScanner(
            accept = { raw ->
                val link = PairingLink.parse(raw)
                if (link == null) {
                    wrongCode = true
                    false
                } else {
                    onLink(link)
                    true
                }
            },
            onError = onError,
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(RoundedCornerShape(16.dp)),
        )
        Spacer(Modifier.height(12.dp))
        if (wrongCode) {
            Text("That isn't a Loom pairing code.", color = MaterialTheme.colorScheme.error)
        }
        Spacer(Modifier.weight(1f))
        TextButton(onClick = onCancel) { Text("Cancel") }
    }
}

@Composable
private fun ManualPane(onPair: (Endpoint, String) -> Unit, onCancel: () -> Unit) {
    val container = LocalContext.current.container
    val scope = rememberCoroutineScope()
    var address by rememberSaveable { mutableStateOf("") }
    var code by rememberSaveable { mutableStateOf("") }
    var addressError by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf<Pair<Endpoint, String>?>(null) }

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .imePadding()
            .padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Enter pairing details", style = MaterialTheme.typography.titleLarge)
        Text(
            "Use the address and code under Pair a phone in Loom's Settings.",
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        OutlinedTextField(
            value = address,
            onValueChange = { address = it; addressError = null },
            label = { Text("Address") },
            placeholder = { Text("100.101.102.103:7520") },
            singleLine = true,
            isError = addressError != null,
            supportingText = addressError?.let { { Text(it) } },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next),
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = code,
            onValueChange = { code = it.take(9) },
            label = { Text("Code") },
            placeholder = { Text("ABCD-2345") },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.Characters,
                keyboardType = KeyboardType.Ascii,
                imeAction = ImeAction.Done,
            ),
            modifier = Modifier.fillMaxWidth(),
        )
        val canSubmit = address.isNotBlank() && PairingLink.normalizeCode(code).length == 8 && !checking
        Button(
            onClick = {
                val parsed = PairingLink.parseAddress(address)
                if (parsed == null) {
                    addressError = "Use host:port, like 100.101.102.103:7520"
                    return@Button
                }
                checking = true
                scope.launch {
                    try {
                        val fp = container.client.probeFingerprint(parsed.first, parsed.second)
                        confirm = Endpoint(parsed.first, parsed.second, fp) to code
                    } catch (e: RemoteException) {
                        addressError = e.message
                    } finally {
                        checking = false
                    }
                }
            },
            enabled = canSubmit,
            modifier = Modifier.fillMaxWidth().height(52.dp),
        ) {
            if (checking) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) else Text("Continue")
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
            TextButton(onClick = onCancel) { Text("Back") }
        }
    }

    confirm?.let { (endpoint, typed) ->
        ConfirmDialog(
            title = "Check the certificate",
            body = "Loom at ${endpoint.authority} has certificate ${shortFingerprint(endpoint.fingerprint.orEmpty())}. " +
                "Pair only if it matches the one shown under Remote Control in Loom's Settings.",
            confirm = "It matches",
            destructive = false,
            onConfirm = {
                confirm = null
                onPair(endpoint, typed)
            },
            onDismiss = { confirm = null },
        )
    }
}
