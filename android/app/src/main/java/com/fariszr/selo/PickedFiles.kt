package com.fariszr.selo

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract.Document
import android.util.Log
import androidx.activity.result.contract.ActivityResultContracts
import com.fariszr.selo.engine.Files
import com.fariszr.selo.engine.OpenFile

private const val TAG = "PickedFiles"

// Android 11 and later silently drop an app's oldest access beyond this.
private const val MAX_KEPT = 512

/** Picks files that Selo can still read after it was stopped. */
class PickFiles : ActivityResultContracts.OpenMultipleDocuments() {
    // Without this the picker also offers documents that have no bytes to send.
    override fun createIntent(context: Context, input: Array<String>): Intent =
        super.createIntent(context, input).addCategory(Intent.CATEGORY_OPENABLE)
}

/** Lasting access to the files picked in Selo, until they are sent. */
class PickedFiles(private val resolver: ContentResolver) : Files {
    /** Returns the files that stay readable. Not every provider allows it. */
    fun keep(uris: Set<Uri>): Set<Uri> {
        val kept = resolver.persistedUriPermissions.mapTo(HashSet()) { it.uri }
        return uris.filterTo(HashSet()) { uri ->
            uri in kept || kept.size < MAX_KEPT && runCatching {
                resolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                kept.add(uri)
            }.onFailure { Log.i(TAG, "No lasting access", it) }.isSuccess
        }
    }

    fun modified(uri: Uri): ULong? = runCatching {
        resolver.query(uri, arrayOf(Document.COLUMN_LAST_MODIFIED), null, null, null)?.use { row ->
            if (row.moveToFirst() && !row.isNull(0)) row.getLong(0).toULong() else null
        }
    }.getOrNull()

    override fun reopen(uri: String): OpenFile? = runCatching {
        val parsed = Uri.parse(uri)
        resolver.openFileDescriptor(parsed, "r")?.let {
            OpenFile(fd = it.detachFd(), name = "", modifiedMs = modified(parsed))
        }
    }.onFailure { Log.w(TAG, "Could not open a picked file again", it) }.getOrNull()

    override fun release(uri: String) {
        // Access to a deleted file is already gone.
        runCatching {
            resolver.releasePersistableUriPermission(Uri.parse(uri), Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }
}
