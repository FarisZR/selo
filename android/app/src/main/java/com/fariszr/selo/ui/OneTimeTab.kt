package com.fariszr.selo.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import android.os.PersistableBundle
import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.toShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.fariszr.selo.Core
import com.fariszr.selo.EXTRA_IS_SENSITIVE
import com.fariszr.selo.PickFiles
import com.fariszr.selo.R
import com.fariszr.selo.SharedItems
import com.fariszr.selo.engine.ReceiveCode
import com.fariszr.selo.engine.Transfer
import com.fariszr.selo.seloCore
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun OneTimeTab(
    initialLink: String?,
    initialItems: SharedItems?,
    onLinkHandled: () -> Unit,
    transfers: List<Transfer>,
    modifier: Modifier,
    compactHeight: Boolean,
    onOpenSettings: () -> Unit,
    onFinish: () -> Unit,
) {
    val context = LocalContext.current
    val resources = LocalResources.current
    val core = context.seloCore
    val scope = rememberCoroutineScope()
    val pager = rememberPagerState { 2 }
    val focus = LocalFocusManager.current
    var scanning by remember { mutableStateOf(false) }
    var retry by remember { mutableStateOf(0) }
    var receiveError by remember { mutableStateOf<String?>(null) }
    var expires by remember { mutableStateOf("") }
    var code by remember { mutableStateOf<ReceiveCode?>(null) }
    var link by rememberSaveable { mutableStateOf(initialLink) }
    // Match sendOnce: an empty list sends text. Null means we’re still choosing.
    var selection by rememberSaveable { mutableStateOf<List<Uri>?>(null) }
    var text by rememberSaveable { mutableStateOf("") }
    var writing by rememberSaveable { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var preparing by remember { mutableStateOf(false) }
    LaunchedEffect(initialLink) {
        if (initialLink != null) {
            scanning = false
            writing = false
            error = null
            link = initialLink
            initialItems?.let {
                selection = it.uris
                text = it.text.orEmpty()
            }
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
            receiveError = resources.getString(R.string.this_code_has_expired)
        } catch (e: Exception) {
            if (e is kotlinx.coroutines.CancellationException) throw e
            receiveError = Core.readableError(context, e)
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
        error = if (granted) null else resources.getString(R.string.allow_camera_access_to_scan_or)
    }
    val files = rememberLauncherForActivityResult(PickFiles()) { selected ->
        if (selected.isEmpty()) return@rememberLauncherForActivityResult
        selection = selected
        error = null
    }
    fun send(target: String) {
        if (preparing) return
        val selected = selection ?: return
        scanning = false
        if (!target.startsWith(RECEIVE_PREFIX)) {
            error = resources.getString(R.string.pairing_code_for_one_time_send)
            return
        }
        focus.clearFocus()
        preparing = true
        if (selected.isEmpty()) {
            core.sendOnce(target, emptyList(), text)
            onFinish()
            return
        }
        scope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    val opened = Core.openFilesFromUris(context, selected, picked = true)
                    if (opened.size != selected.size) {
                        Core.closeOpenFiles(opened)
                        throw IOException(resources.getString(R.string.could_not_open_all_selected_files))
                    }
                    core.sendOnce(target, opened, null)
                }
            }.onSuccess { onFinish() }.onFailure { error = Core.readableError(context, it) }
            preparing = false
        }
    }
    fun pasteLink() {
        scanning = false
        error = null
        link = readClipboardText(context)?.trim()?.takeIf { it.startsWith(RECEIVE_PREFIX) || it.startsWith(PAIR_PREFIX) }.orEmpty()
    }
    fun changeContent() {
        focus.clearFocus()
        error = null
        selection = null
    }
    fun useCode() {
        focus.clearFocus()
        error = null
        link = null
    }
    fun select(sending: Boolean) {
        focus.clearFocus()
        scanning = false
        scope.launch { pager.animateScrollToPage(if (sending) 0 else 1) }
    }

    BackHandler {
        when {
            preparing -> Unit
            scanning -> scanning = false
            pager.currentPage == 1 -> select(true)
            selection != null && link != null -> useCode()
            selection != null -> changeContent()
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
                        Icon(painterResource(R.drawable.ic_settings), stringResource(R.string.settings))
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
                    onCodeScanned = { if (scanning && pager.currentPage == 0) send(it) },
                    onPasteClick = ::pasteLink,
                )
            } else {
                AnimatedContent(selection, label = "send-step") { uris ->
                    if (uris == null) {
                        SendStep(
                            number = 1,
                            icon = R.drawable.ic_folder,
                            title = stringResource(R.string.what_are_you_sending),
                            hint = if (link == null) stringResource(R.string.next_scan_a_code_or_paste) else stringResource(R.string.next_confirm_the_one_time_link),
                        ) {
                            SendButton(stringResource(R.string.choose_files)) { files.launch(arrayOf("*/*")) }
                            FilledTonalButton(
                                onClick = { writing = true },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            ) { Text(stringResource(R.string.enter_text)) }
                        }
                    } else {
                        val address = link
                        SendStep(
                            number = 2,
                            icon = if (address == null) R.drawable.ic_qr_scanner else R.drawable.ic_paste,
                            title = if (address == null) stringResource(R.string.whos_receiving) else stringResource(R.string.send_with_a_link),
                            hint = if (address == null) stringResource(R.string.ask_them_to_open_receive_in) else null,
                        ) {
                            Selection(uris, text, enabled = !preparing, onChange = ::changeContent)
                            if (address == null) {
                                SendButton(if (preparing) stringResource(R.string.preparing_files) else stringResource(R.string.scan_to_send), !preparing) {
                                    camera.launch(Manifest.permission.CAMERA)
                                }
                                FilledTonalButton(
                                    onClick = ::pasteLink,
                                    enabled = !preparing,
                                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                                ) { Text(stringResource(R.string.paste_link)) }
                            } else {
                                LinkActions(
                                    link = address,
                                    preparing = preparing,
                                    onLinkChange = { link = it; error = null },
                                    onSend = { send(address) },
                                    onUseCode = ::useCode,
                                )
                            }
                            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        }
                    }
                }
            }
        }
    }

    if (writing) {
        AlertDialog(
            onDismissRequest = { writing = false },
            title = { Text(stringResource(R.string.enter_text)) },
            text = {
                val focusRequester = remember { FocusRequester() }
                LaunchedEffect(Unit) { focusRequester.requestFocus() }
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    placeholder = { Text(stringResource(R.string.message_or_link)) },
                    minLines = 2,
                    maxLines = 6,
                    modifier = Modifier.fillMaxWidth().focusRequester(focusRequester),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = text.isNotBlank(),
                    onClick = {
                        writing = false
                        selection = emptyList()
                    },
                ) { Text(stringResource(R.string.next_step)) }
            },
            dismissButton = {
                TextButton(onClick = { writing = false }) { Text(stringResource(R.string.cancel)) }
            },
        )
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SendStep(
    number: Int,
    icon: Int,
    title: String,
    hint: String?,
    actions: @Composable () -> Unit,
) {
    val typing = WindowInsets.isImeVisible
    val compact = typing || LocalWindowInfo.current.containerDpSize.height < 480.dp
    TransferPanes(
        alignment = Alignment.Center,
        first = {
            Column(
                Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 8.dp),
            ) {
                if (!typing) {
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer,
                        shape = MaterialShapes.Cookie12Sided.toShape(),
                    ) {
                        val padding = if (compact) 16.dp else 32.dp
                        Icon(painterResource(icon), null, Modifier.padding(padding).size(if (compact) 32.dp else 48.dp))
                    }
                }
                Text(
                    stringResource(R.string.step_of_2, number),
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(top = if (compact) 0.dp else 12.dp),
                )
                Text(title, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
                if (hint != null) {
                    Text(hint, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                }
            }
        },
        second = {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                Column(
                    Modifier.widthIn(max = 360.dp).fillMaxWidth(),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 12.dp),
                ) { actions() }
            }
        },
    )
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SendButton(label: String, enabled: Boolean = true, onClick: () -> Unit) {
    val size = ButtonDefaults.MediumContainerHeight
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth().heightIn(min = size),
        shapes = ButtonDefaults.shapesFor(size),
        contentPadding = ButtonDefaults.contentPaddingFor(size),
    ) { Text(label, style = ButtonDefaults.textStyleFor(size)) }
}

@Composable
private fun Selection(uris: List<Uri>, text: String, enabled: Boolean, onChange: () -> Unit) {
    val context = LocalContext.current
    val uri = uris.singleOrNull()
    val name by produceState<String?>(null, uri) {
        value = uri?.let { withContext(Dispatchers.IO) { Core.queryDisplayName(context, it) } }
    }
    val summary = when (uris.size) {
        0 -> text.trim()
        1 -> name ?: stringResource(R.string.one_file)
        else -> stringResource(R.string.file_count, uris.size)
    }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.large,
    ) {
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                summary,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            TextButton(enabled = enabled, onClick = onChange) { Text(stringResource(R.string.change_action)) }
        }
    }
}

@Composable
private fun LinkActions(
    link: String,
    preparing: Boolean,
    onLinkChange: (String) -> Unit,
    onSend: () -> Unit,
    onUseCode: () -> Unit,
) {
    val valid = link.startsWith(RECEIVE_PREFIX) && link.length > RECEIVE_PREFIX.length
    val invalid = link.isNotEmpty() && !valid
    OutlinedTextField(
        value = link,
        onValueChange = { onLinkChange(it.trim()) },
        enabled = !preparing,
        singleLine = true,
        label = { Text(stringResource(R.string.one_time_link)) },
        placeholder = { Text(stringResource(R.string.paste_a_link)) },
        isError = invalid,
        trailingIcon = {
            if (link.isNotEmpty()) {
                IconButton(enabled = !preparing, onClick = { onLinkChange("") }) {
                    Icon(painterResource(R.drawable.ic_close), stringResource(R.string.clear_link))
                }
            }
        },
        modifier = Modifier.fillMaxWidth(),
    )
    if (invalid) {
        val hint = if (link.startsWith(PAIR_PREFIX)) R.string.pairing_code_for_one_time_send else R.string.use_a_one_time_transfer_link
        Text(stringResource(hint), color = MaterialTheme.colorScheme.error)
    }
    SendButton(if (preparing) stringResource(R.string.preparing_files) else stringResource(R.string.send), valid && !preparing, onSend)
    TextButton(enabled = !preparing, onClick = onUseCode) { Text(stringResource(R.string.use_a_code_instead)) }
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
    val resources = LocalResources.current
    val window = LocalWindowInfo.current.containerDpSize
    TransferPanes(
        first = { availableHeight ->
            val codeSize = if (window.width >= 600.dp) 392.dp else 320.dp
            val size = minOf(codeSize, availableHeight.coerceAtLeast(168.dp))
            val qr = remember(code) { code?.let { QrCode.render(it.link, 960) } }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                when {
                    error != null -> Text(error, color = MaterialTheme.colorScheme.error)
                    code == null -> LoadingIndicator()
                    qr == null -> Text(stringResource(R.string.couldnt_show_the_code_copy_the))
                    else -> Surface(
                        color = Color.White,
                        shape = MaterialTheme.shapes.extraLarge,
                        modifier = Modifier.widthIn(max = size).fillMaxWidth().aspectRatio(1f),
                    ) {
                        Image(qr.asImageBitmap(), stringResource(R.string.one_time_transfer_code), Modifier.padding(20.dp))
                    }
                }
            }
        },
        second = {
            TransferSection(if (error == null) stringResource(R.string.receive_once) else stringResource(R.string.receive_a_new_transfer)) {
                if (error == null) {
                    Text(stringResource(R.string.anyone_with_this_code_can_send))
                    if (code != null) {
                        Text(stringResource(R.string.expires_at, expires), style = MaterialTheme.typography.labelLarge)
                        Button(
                            onClick = {
                                val clip = ClipData.newPlainText(resources.getString(R.string.one_time_transfer), code.link)
                                clip.description.extras = PersistableBundle().apply {
                                    putBoolean(EXTRA_IS_SENSITIVE, true)
                                }
                                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        ) {
                            Icon(painterResource(R.drawable.ic_copy), null)
                            Text(stringResource(R.string.copy_link), Modifier.padding(start = 8.dp))
                        }
                    }
                } else {
                    Button(onClick = onRetry, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.show_new_code)) }
                }
                TextButton(onClick = onStop, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.stop_receiving)) }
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
    alignment: Alignment = Alignment.TopCenter,
    first: @Composable (Dp) -> Unit,
    second: @Composable () -> Unit,
) {
    val compact = LocalWindowInfo.current.containerDpSize.height < 480.dp
    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = alignment) {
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
                verticalAlignment = Alignment.CenterVertically,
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
