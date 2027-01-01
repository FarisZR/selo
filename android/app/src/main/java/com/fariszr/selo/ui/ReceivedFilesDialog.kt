package com.fariszr.selo.ui

import android.app.DownloadManager
import android.content.Intent
import android.widget.Toast
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.fariszr.selo.R
import com.fariszr.selo.engine.Transfer
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun ReceivedFilesDialog(transfer: Transfer, onClose: () -> Unit) {
    val context = LocalContext.current
    val resources = LocalResources.current
    val roots = remember(transfer) { transfer.saved.map(::File) }
    val start = roots.singleOrNull()
    var directory by remember(roots) { mutableStateOf(start) }
    val folder = directory

    fun back() {
        when {
            folder == start -> onClose()
            folder in roots -> directory = null
            else -> directory = folder?.parentFile
        }
    }

    AlertDialog(
        onDismissRequest = ::back,
        title = {
            Text(folder?.name ?: transferTitle(context, transfer), maxLines = 2, overflow = TextOverflow.Ellipsis)
        },
        text = {
            key(folder) {
                val entries by produceState<List<Pair<File, Boolean>>?>(null) {
                    value = withContext(Dispatchers.IO) {
                        try {
                            val files = if (folder == null) roots else folder.listFiles()?.sortedBy { it.name }.orEmpty()
                            files.map { it to it.isDirectory }
                        } catch (_: SecurityException) {
                            emptyList()
                        }
                    }
                }
                val files = entries
                when {
                    files == null -> Text(stringResource(R.string.loading))
                    files.isEmpty() -> Text(stringResource(R.string.could_not_read_this_file))
                    else -> LazyColumn(Modifier.heightIn(max = 360.dp)) {
                        items(files) { (file, isFolder) ->
                            Row(
                                modifier = Modifier.fillMaxWidth()
                                    .clickable(role = Role.Button) {
                                        if (isFolder) directory = file else openReceivedFile(context, file)
                                    }
                                    .heightIn(min = 48.dp)
                                    .padding(vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                if (isFolder) Icon(painterResource(R.drawable.ic_folder), contentDescription = null)
                                Text(file.name, style = MaterialTheme.typography.bodyLarge)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                runCatching { context.startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS)) }
                    .onFailure {
                        val message = resources.getString(R.string.no_app_can_open, resources.getString(R.string.downloads))
                        Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
                    }
            }) { Text(stringResource(R.string.open_downloads)) }
        },
        dismissButton = {
            TextButton(onClick = ::back) {
                Text(stringResource(if (folder == start) R.string.close else R.string.back))
            }
        },
    )
}
