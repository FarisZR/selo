package com.fariszr.selo.ui

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.compose.CameraXViewfinder
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.SurfaceRequest
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.fariszr.selo.Core
import com.fariszr.selo.Push
import com.fariszr.selo.R
import com.fariszr.selo.engine.Device
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal const val PAIR_PREFIX = "selo://pair/"
internal const val RECEIVE_PREFIX = "selo://receive/"

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun PairingScreen(
    core: Core,
    activity: Activity?,
    onPairedDone: (Device) -> Unit,
    onOneTime: (String) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()

    var pairLink by remember { mutableStateOf<String?>(null) }
    var oneTimeLink by remember { mutableStateOf<String?>(null) }
    var linkError by remember { mutableStateOf<String?>(null) }
    var scanning by remember { mutableStateOf(false) }
    var cameraDenied by remember { mutableStateOf(false) }
    var showPasteDialog by remember { mutableStateOf(false) }
    var pairingInProgress by remember { mutableStateOf(false) }
    var pairError by remember { mutableStateOf<String?>(null) }
    var pairedDevice by remember { mutableStateOf<Device?>(null) }

    BackHandler(enabled = true) {
        if (scanning) {
            scanning = false
        } else if (!pairingInProgress && pairedDevice == null) {
            onClose()
        }
    }

    DisposableEffect(core) {
        val lease = core.acquire("pairing")
        onDispose {
            core.stopPairingAsync()
            lease.close()
        }
    }

    LaunchedEffect(core) {
        // Wait briefly for push registration so the peer receives our wake target during pairing.
        Push.ensureRegistered(activity, context, core, waitTimeoutMs = 3_500L)
        runCatching { core.startPairing() }
            .onSuccess { pairLink = it }
            .onFailure { linkError = it.message ?: resources.getString(R.string.could_not_create_a_pairing_code) }
    }

    // Celebrate if the other device scans our QR code first.
    LaunchedEffect(core) {
        val device = core.pairedEvents.first()
        if (pairedDevice == null) {
            scanning = false
            pairingInProgress = false
            pairedDevice = device
        }
    }

    LaunchedEffect(pairedDevice?.id) {
        val device = pairedDevice ?: return@LaunchedEffect
        delay(1_200L)
        onPairedDone(device)
    }

    fun submitLink(raw: String) {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || pairingInProgress || pairedDevice != null) return
        scanning = false
        pairError = null
        if (trimmed.startsWith(RECEIVE_PREFIX)) {
            oneTimeLink = trimmed
            return
        }
        pairingInProgress = true
        scope.launch {
            runCatching { core.pair(trimmed) }
                .onSuccess { device ->
                    pairingInProgress = false
                    pairedDevice = device
                }
                .onFailure { err ->
                    pairingInProgress = false
                    pairError = err.message ?: resources.getString(R.string.could_not_pair)
                }
        }
    }

    val cameraPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            cameraDenied = false
            pairError = null
            scanning = true
        } else {
            cameraDenied = true
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (scanning) stringResource(R.string.scan_code) else stringResource(R.string.add_device)) },
                navigationIcon = {
                    IconButton(
                        onClick = {
                            if (scanning) scanning = false else onClose()
                        },
                    ) {
                        Icon(
                            painter = painterResource(R.drawable.ic_arrow_back),
                            contentDescription = stringResource(R.string.back),
                        )
                    }
                },
            )
        },
    ) { innerPadding ->
        AnimatedContent(
            targetState = when {
                pairedDevice != null -> PairingViewState.Paired
                pairingInProgress -> PairingViewState.Pairing
                scanning -> PairingViewState.Scanning
                else -> PairingViewState.ShowCode
            },
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            label = "pairing-state",
        ) { state ->
            when (state) {
                PairingViewState.Paired -> {
                    val device = pairedDevice
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            Surface(
                                shape = CircleShape,
                                color = MaterialTheme.colorScheme.primaryContainer,
                                modifier = Modifier.size(72.dp),
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(
                                        painter = painterResource(R.drawable.ic_check),
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onPrimaryContainer,
                                        modifier = Modifier.size(36.dp),
                                    )
                                }
                            }
                            Text(
                                text = stringResource(R.string.paired_with, device?.name.orEmpty()),
                                style = MaterialTheme.typography.headlineSmall,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }

                PairingViewState.Pairing -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            LoadingIndicator()
                            Text(
                                text = stringResource(R.string.pairing),
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }
                    }
                }

                PairingViewState.Scanning -> {
                    QrScannerView(
                        onCodeScanned = { code -> if (scanning) submitLink(code) },
                        onPasteClick = {
                            scanning = false
                            showPasteDialog = true
                        },
                    )
                }

                PairingViewState.ShowCode -> {
                    val qrBitmap = remember(pairLink) {
                        pairLink?.let { QrCode.render(it, 960) }
                    }

                    @Composable
                    fun QrCard(modifier: Modifier = Modifier) {
                        Surface(
                            shape = RoundedCornerShape(28.dp),
                            color = MaterialTheme.colorScheme.surfaceContainerHigh,
                            modifier = modifier,
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(20.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(14.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .sizeIn(maxWidth = 320.dp, maxHeight = 320.dp)
                                        .fillMaxWidth()
                                        .aspectRatio(1f)
                                        .clip(RoundedCornerShape(20.dp))
                                        .background(Color.White)
                                        .semantics { contentDescription = resources.getString(R.string.pairing_qr_code) },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    when {
                                        qrBitmap != null -> {
                                            Image(
                                                bitmap = qrBitmap.asImageBitmap(),
                                                contentDescription = stringResource(R.string.pairing_qr_code),
                                                modifier = Modifier
                                                    .fillMaxSize()
                                                    .padding(14.dp),
                                            )
                                        }
                                        linkError != null -> {
                                            Text(
                                                text = linkError.orEmpty(),
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = Color.Black,
                                                textAlign = TextAlign.Center,
                                                modifier = Modifier.padding(16.dp),
                                            )
                                        }
                                        else -> {
                                            LoadingIndicator()
                                        }
                                    }
                                }

                                Text(
                                    text = stringResource(R.string.scan_with_a_trusted_device),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    textAlign = TextAlign.Center,
                                )

                                if (pairLink != null) {
                                    FilledTonalButton(
                                        onClick = { copyToClipboard(context, pairLink!!) },
                                        modifier = Modifier.height(48.dp),
                                    ) {
                                        Icon(
                                            painter = painterResource(R.drawable.ic_copy),
                                            contentDescription = null,
                                            modifier = Modifier.size(18.dp),
                                        )
                                        Spacer(Modifier.width(8.dp))
                                        Text(stringResource(R.string.copy_link))
                                    }
                                }
                            }
                        }
                    }

                    @Composable
                    fun PairingActions(modifier: Modifier = Modifier) {
                        Column(
                            modifier = modifier,
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (pairError != null) {
                                Surface(
                                    shape = RoundedCornerShape(16.dp),
                                    color = MaterialTheme.colorScheme.errorContainer,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Text(
                                        text = pairError.orEmpty(),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = MaterialTheme.colorScheme.onErrorContainer,
                                        modifier = Modifier.padding(16.dp),
                                    )
                                }
                            }

                            if (cameraDenied) {
                                Text(
                                    text = stringResource(R.string.camera_permission_is_needed_to_scan),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    textAlign = TextAlign.Center,
                                )
                            }

                            Button(
                                onClick = {
                                    val granted = ContextCompat.checkSelfPermission(
                                        context,
                                        Manifest.permission.CAMERA,
                                    ) == PackageManager.PERMISSION_GRANTED
                                    if (granted) {
                                        pairError = null
                                        scanning = true
                                    } else {
                                        cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
                                    }
                                },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(52.dp),
                            ) {
                                Icon(
                                    painter = painterResource(R.drawable.ic_qr_scanner),
                                    contentDescription = null,
                                    modifier = Modifier.size(20.dp),
                                )
                                Spacer(Modifier.width(10.dp))
                                Text(stringResource(R.string.scan_code))
                            }

                            OutlinedButton(
                                onClick = {
                                    pairError = null
                                    showPasteDialog = true
                                },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(52.dp),
                            ) {
                                Icon(
                                    painter = painterResource(R.drawable.ic_paste),
                                    contentDescription = null,
                                    modifier = Modifier.size(20.dp),
                                )
                                Spacer(Modifier.width(10.dp))
                                Text(stringResource(R.string.paste_link))
                            }
                        }
                    }

                    BoxWithConstraints(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.Center,
                    ) {
                        val wide = maxWidth >= 600.dp
                        if (wide) {
                            Row(
                                modifier = Modifier
                                    .widthIn(max = 896.dp)
                                    .fillMaxWidth()
                                    .verticalScroll(rememberScrollState())
                                    .padding(horizontal = 32.dp, vertical = 20.dp),
                                horizontalArrangement = Arrangement.spacedBy(32.dp, Alignment.CenterHorizontally),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                QrCard(
                                    modifier = Modifier
                                        .widthIn(max = 384.dp)
                                        .weight(1f),
                                )
                                PairingActions(
                                    modifier = Modifier
                                        .widthIn(max = 384.dp)
                                        .weight(1f),
                                )
                            }
                        } else {
                            Column(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .verticalScroll(rememberScrollState())
                                    .padding(horizontal = 24.dp, vertical = 16.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(20.dp),
                            ) {
                                QrCard(
                                    modifier = Modifier
                                        .widthIn(max = 340.dp)
                                        .fillMaxWidth(),
                                )
                                PairingActions(
                                    modifier = Modifier
                                        .widthIn(max = 340.dp)
                                        .fillMaxWidth(),
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    if (pairedDevice == null) oneTimeLink?.let { link ->
        AlertDialog(
            onDismissRequest = { oneTimeLink = null },
            text = { Text(stringResource(R.string.switch_to_one_time_send)) },
            confirmButton = {
                TextButton(onClick = { onOneTime(link) }) { Text(stringResource(R.string.one_time_transfer)) }
            },
            dismissButton = {
                TextButton(onClick = { oneTimeLink = null }) { Text(stringResource(R.string.cancel)) }
            },
        )
    }

    if (showPasteDialog) {
        val initialClip = remember {
            readClipboardText(context)?.trim()?.takeIf { it.startsWith(PAIR_PREFIX) || it.startsWith(RECEIVE_PREFIX) }.orEmpty()
        }
        var linkDraft by remember { mutableStateOf(initialClip) }

        AlertDialog(
            onDismissRequest = { showPasteDialog = false },
            title = { Text(stringResource(R.string.paste_pairing_link)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = linkDraft,
                        onValueChange = { linkDraft = it },
                        placeholder = { Text("selo://pair/...") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (linkDraft.isEmpty()) {
                        Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
                            TextButton(
                                onClick = {
                                    readClipboardText(context)?.let { linkDraft = it.trim() }
                                },
                            ) {
                                Text(stringResource(R.string.paste_from_clipboard))
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(
                    enabled = linkDraft.trim().isNotEmpty(),
                    onClick = {
                        showPasteDialog = false
                        submitLink(linkDraft)
                    },
                ) {
                    Text(stringResource(R.string.pair))
                }
            },
            dismissButton = {
                TextButton(onClick = { showPasteDialog = false }) {
                    Text(stringResource(R.string.cancel))
                }
            },
        )
    }
}

private enum class PairingViewState {
    ShowCode,
    Scanning,
    Pairing,
    Paired,
}

@Composable
internal fun QrScannerView(
    oneTime: Boolean = false,
    onCodeScanned: (String) -> Unit,
    onPasteClick: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var surfaceRequest by remember { mutableStateOf<SurfaceRequest?>(null) }
    val matched = remember { AtomicBoolean(false) }
    val mainExecutor = remember(context) { ContextCompat.getMainExecutor(context) }

    LaunchedEffect(lifecycleOwner) {
        val provider = withContext(Dispatchers.IO) {
            ProcessCameraProvider.getInstance(context).get()
        }
        val camera = when {
            provider.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA) -> CameraSelector.DEFAULT_BACK_CAMERA
            provider.hasCamera(CameraSelector.DEFAULT_FRONT_CAMERA) -> CameraSelector.DEFAULT_FRONT_CAMERA
            else -> {
                onPasteClick()
                return@LaunchedEffect
            }
        }
        val preview = Preview.Builder().build().apply {
            setSurfaceProvider { request -> surfaceRequest = request }
        }
        val analyzerExecutor = Executors.newSingleThreadExecutor()
        val decoder = QrCode.Decoder()
        val analysis = ImageAnalysis.Builder()
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
            .build()
            .apply {
                setAnalyzer(analyzerExecutor) { image ->
                    try {
                        if (!matched.get()) {
                            val text = decoder.decode(image)?.trim()
                            if (text != null && (text.startsWith(PAIR_PREFIX) || text.startsWith(RECEIVE_PREFIX)) &&
                                matched.compareAndSet(false, true)
                            ) {
                                mainExecutor.execute { onCodeScanned(text) }
                            }
                        }
                    } finally {
                        image.close()
                    }
                }
            }
        try {
            provider.unbindAll()
            provider.bindToLifecycle(
                lifecycleOwner,
                camera,
                preview,
                analysis,
            )
            kotlinx.coroutines.awaitCancellation()
        } finally {
            provider.unbindAll()
            analyzerExecutor.shutdown()
        }
    }

    @Composable
    fun Camera(modifier: Modifier) {
        Box(
            modifier = modifier.clip(MaterialTheme.shapes.extraLarge).background(Color.Black),
            contentAlignment = Alignment.Center,
        ) {
            surfaceRequest?.let { request ->
                CameraXViewfinder(surfaceRequest = request, modifier = Modifier.fillMaxSize())
            }
        }
    }

    @Composable
    fun Instructions(modifier: Modifier = Modifier) {
        Column(
            modifier.verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = if (oneTime) stringResource(R.string.scan_their_one_time_code_to) else stringResource(R.string.point_the_camera_at_the_pairing),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            OutlinedButton(onClick = onPasteClick, modifier = Modifier.height(48.dp)) {
                Text(stringResource(R.string.paste_link_instead))
            }
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        if (maxWidth > maxHeight && maxWidth >= 600.dp) {
            Row(
                modifier = Modifier.widthIn(max = 960.dp).fillMaxWidth().padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(24.dp, Alignment.CenterHorizontally),
            ) {
                Camera(Modifier.weight(2f, fill = false).aspectRatio(1f, matchHeightConstraintsFirst = true))
                Instructions(Modifier.weight(1f))
            }
        } else {
            Column(
                modifier = Modifier.widthIn(max = 560.dp).fillMaxSize().padding(16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
            ) {
                Camera(Modifier.weight(1f, fill = false).fillMaxWidth().aspectRatio(1f))
                Instructions()
            }
        }
    }
}
