package io.github.fariszr.selo.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.os.PersistableBundle
import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.fariszr.selo.Core
import io.github.fariszr.selo.EXTRA_IS_SENSITIVE
import io.github.fariszr.selo.R
import io.github.fariszr.selo.engine.ReceiveCode
import io.github.fariszr.selo.engine.Transfer
import io.github.fariszr.selo.seloCore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun OneTimeTab(
    initialLink: String?,
    onLinkHandled: () -> Unit,
    transfers: List<Transfer>,
    modifier: Modifier,
    compactHeight: Boolean,
    onOpenSettings: () -> Unit,
    onFinish: () -> Unit,
) {
    val context = LocalContext.current
    val core = context.seloCore
    val scope = rememberCoroutineScope()
    val pager = rememberPagerState { 2 }
    val focus = LocalFocusManager.current
    var scanning by remember { mutableStateOf(false) }
    var retry by remember { mutableStateOf(0) }
    var receiveError by remember { mutableStateOf<String?>(null) }
    var expires by remember { mutableStateOf("") }
    var code by remember { mutableStateOf<ReceiveCode?>(null) }
    var link by rememberSaveable { mutableStateOf(initialLink.orEmpty()) }
    var text by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var preparing by remember { mutableStateOf(false) }
    val valid = link.trim().startsWith("selo://receive/")
    LaunchedEffect(initialLink) {
        if (initialLink != null) {
            scanning = false
            error = null
            link = initialLink
            pager.scrollToPage(0)
            onLinkHandled()
        }
    }
    // A partial swipe can compose both pages. Only a settled Receive page
    // should start a session or replace the code someone is scanning.
    LaunchedEffect(pager.settledPage, retry) {
        if (pager.settledPage != 1) return@LaunchedEffect
        focus.clearFocus()
        scanning = false
        receiveError = null
        val lease = core.acquire("receive-once")
        var session: ReceiveCode? = null
        try {
            withContext(NonCancellable) {
                session = core.withEngine { it.startReceiving() }
                expires = DateFormat.getTimeFormat(context).format(System.currentTimeMillis() + CODE_LIFETIME)
                code = session
            }
            delay(CODE_LIFETIME)
            receiveError = "This code has expired."
        } catch (e: Exception) {
            if (e is kotlinx.coroutines.CancellationException) throw e
            receiveError = Core.readableError(e)
        } finally {
            session?.let { ticket ->
                withContext(NonCancellable) {
                    runCatching { core.withEngine { it.stopReceiving(ticket.id) } }
                }
            }
            if (code === session) code = null
            lease.close()
        }
    }
    val claimed = code?.let { ticket -> transfers.any { it.id == ticket.id && it.incoming } } == true
    LaunchedEffect(claimed) { if (claimed) onFinish() }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        scanning = granted
        error = if (granted) null else "Allow camera access to scan, or paste a link."
    }
    val files = rememberLauncherForActivityResult(ActivityResultContracts.GetMultipleContents()) { uris ->
        if (uris.isEmpty()) return@rememberLauncherForActivityResult
        val target = link.trim()
        preparing = true
        scope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    val opened = Core.openFilesFromUris(context, uris)
                    if (opened.isEmpty()) error("Could not open these files")
                    core.sendOnce(target, opened, null)
                }
            }.onSuccess { onFinish() }.onFailure { error = Core.readableError(it) }
            preparing = false
        }
    }
    fun select(sending: Boolean) {
        focus.clearFocus()
        scanning = false
        scope.launch { pager.animateScrollToPage(if (sending) 0 else 1) }
    }

    BackHandler {
        when {
            scanning -> scanning = false
            pager.currentPage == 1 -> select(true)
            else -> onFinish()
        }
    }
    Column(modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        if (!compactHeight || !WindowInsets.isImeVisible) {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                SendReceiveSwitch(
                    sending = pager.currentPage == 0,
                    onSelect = ::select,
                    enabled = !preparing,
                    modifier = Modifier
                        .padding(horizontal = if (compactHeight) 56.dp else 20.dp)
                        .widthIn(max = 408.dp)
                        .padding(vertical = if (compactHeight) 0.dp else 8.dp),
                )
                if (compactHeight) {
                    IconButton(onClick = onOpenSettings, modifier = Modifier.align(Alignment.CenterEnd)) {
                        Icon(painterResource(R.drawable.ic_settings), "Settings")
                    }
                }
            }
        }
        HorizontalPager(
            state = pager,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            userScrollEnabled = !preparing,
        ) { page ->
            if (page == 1) {
                ReceivePage(
                    code = code,
                    expires = expires,
                    error = receiveError,
                    onRetry = { retry++ },
                    onStop = { select(true) },
                )
            } else if (scanning) {
                QrScannerView(
                    oneTime = true,
                    onCodeScanned = { link = it; scanning = false; error = null },
                    onPasteClick = { scanning = false },
                )
            } else {
                TransferPanes(
                    first = {
                        TransferSection("Recipient") {
                            Text("Ask the other person to open Receive in Selo.")
                            Button(
                                onClick = { camera.launch(Manifest.permission.CAMERA) },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                                enabled = !preparing,
                            ) {
                                Icon(painterResource(R.drawable.ic_qr_scanner), null)
                                Text("Scan code", Modifier.padding(start = 8.dp))
                            }
                            OutlinedTextField(
                                value = link,
                                onValueChange = { link = it.trim(); error = null },
                                enabled = !preparing,
                                singleLine = true,
                                label = { Text("One-time link") },
                                placeholder = { Text("Paste a link") },
                                isError = link.isNotBlank() && !valid,
                                trailingIcon = {
                                    if (link.isNotEmpty()) {
                                        IconButton(enabled = !preparing, onClick = { link = ""; error = null }) {
                                            Icon(painterResource(R.drawable.ic_close), "Clear link")
                                        }
                                    }
                                },
                                modifier = Modifier.fillMaxWidth(),
                            )
                            if (link.isNotBlank() && !valid) {
                                Text("Use a one-time transfer link from Selo.", color = MaterialTheme.colorScheme.error)
                            }
                            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        }
                    },
                    second = {
                        TransferSection("Files or text") {
                            FilledTonalButton(
                                enabled = valid && !preparing,
                                onClick = { files.launch("*/*") },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            ) { Text(if (preparing) "Preparing files…" else "Choose files to send") }
                            OutlinedTextField(
                                value = text,
                                onValueChange = { text = it },
                                label = { Text("Or enter text") },
                                minLines = if (compactHeight) 1 else 2,
                                maxLines = 6,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Button(
                                enabled = valid && text.isNotBlank() && !preparing,
                                onClick = { core.sendOnce(link.trim(), emptyList(), text); onFinish() },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            ) { Text("Send text") }
                        }
                    },
                )
            }
        }
    }
}

private const val CODE_LIFETIME = 600_000L

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun ReceivePage(
    code: ReceiveCode?,
    expires: String,
    error: String?,
    onRetry: () -> Unit,
    onStop: () -> Unit,
) {
    val context = LocalContext.current
    val window = LocalWindowInfo.current.containerDpSize
    TransferPanes(
        alignCenter = true,
        first = { availableHeight ->
            val codeSize = if (window.width >= 600.dp) 392.dp else 320.dp
            val size = minOf(codeSize, availableHeight.coerceAtLeast(168.dp))
            val qr = remember(code) { code?.let { QrCode.render(it.link, 960) } }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                when {
                    error != null -> Text(error, color = MaterialTheme.colorScheme.error)
                    code == null -> LoadingIndicator()
                    qr == null -> Text("Couldn’t show the code. Copy the link instead.")
                    else -> Surface(
                        color = Color.White,
                        shape = MaterialTheme.shapes.extraLarge,
                        modifier = Modifier.widthIn(max = size).fillMaxWidth().aspectRatio(1f),
                    ) {
                        Image(qr.asImageBitmap(), "One-time transfer code", Modifier.padding(20.dp))
                    }
                }
            }
        },
        second = {
            TransferSection(if (error == null) "Receive once" else "Receive a new transfer") {
                if (error == null) {
                    Text("Anyone with this code can send one transfer. Keep this screen open.")
                    if (code != null) {
                        Text("Expires at $expires", style = MaterialTheme.typography.labelLarge)
                        Button(
                            onClick = {
                                val clip = ClipData.newPlainText("One-time transfer", code.link)
                                clip.description.extras = PersistableBundle().apply {
                                    putBoolean(EXTRA_IS_SENSITIVE, true)
                                }
                                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        ) {
                            Icon(painterResource(R.drawable.ic_copy), null)
                            Text("Copy link", Modifier.padding(start = 8.dp))
                        }
                    }
                } else {
                    Button(onClick = onRetry, modifier = Modifier.fillMaxWidth()) { Text("Show new code") }
                }
                TextButton(onClick = onStop, modifier = Modifier.fillMaxWidth()) { Text("Stop receiving") }
            }
        },
    )
}

@Composable
private fun TransferSection(title: String, content: @Composable () -> Unit) {
    val compact = LocalWindowInfo.current.containerDpSize.height < 480.dp
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.extraLarge,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            Modifier.padding(if (compact) 12.dp else 20.dp),
            verticalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 16.dp),
        ) {
            Text(title, style = if (compact) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleLarge)
            content()
        }
    }
}

@Composable
private fun TransferPanes(
    alignCenter: Boolean = false,
    first: @Composable (Dp) -> Unit,
    second: @Composable () -> Unit,
) {
    val compact = LocalWindowInfo.current.containerDpSize.height < 480.dp
    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        // Keep focused fields in the same pane when the keyboard changes the available height.
        val sideBySide = maxWidth >= 840.dp || (maxWidth >= 600.dp && compact)
        val gap = if (compact) 8.dp else 24.dp
        val availableHeight = maxHeight - if (sideBySide) gap * 2 else 32.dp
        val content = Modifier
            .widthIn(max = if (sideBySide) 1000.dp else 560.dp)
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
        if (sideBySide) {
            Row(
                content.padding(horizontal = 24.dp, vertical = gap),
                horizontalArrangement = Arrangement.spacedBy(24.dp),
                verticalAlignment = if (alignCenter) Alignment.CenterVertically else Alignment.Top,
            ) {
                Box(Modifier.weight(1f)) { first(availableHeight) }
                Box(Modifier.weight(1f)) { second() }
            }
        } else {
            Column(content.padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                first(availableHeight)
                second()
            }
        }
    }
}
