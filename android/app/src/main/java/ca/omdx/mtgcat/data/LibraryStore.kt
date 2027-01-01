// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.data

import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import ca.omdx.mtgcat.core.LibraryCodec
import ca.omdx.mtgcat.core.ScanList
import java.io.File

/**
 * Persist the library privately and auto-write YAML to Documents/mtgcat so it
 * survives reinstall and can be copied over USB.
 */
class LibraryStore(private val context: Context, private val list: ScanList) {
    private val jsonFile = File(context.filesDir, "library.json")

    fun load() {
        if (!jsonFile.exists()) return
        try {
            list.replaceAll(LibraryCodec.fromJson(jsonFile.readText()))
        } catch (_: Exception) {
        }
    }

    fun persist() {
        val records = list.snapshot()
        jsonFile.writeText(LibraryCodec.toJson(records))
        val yaml = LibraryCodec.yamlOf(records)
        File(context.filesDir, "cards.yaml").writeText(yaml)
        writeDocuments(yaml)
    }

    fun yaml(): String = LibraryCodec.yamlOf(list.snapshot())

    private fun writeDocuments(yaml: String) {
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                writeMediaStore(yaml)
            } else {
                val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOCUMENTS), "mtgcat")
                dir.mkdirs()
                File(dir, "cards.yaml").writeText(yaml)
            }
        } catch (_: Exception) {
            // Shared storage can fail without permission; private copy still exists.
        }
    }

    private fun writeMediaStore(yaml: String) {
        val resolver = context.contentResolver
        val collection = MediaStore.Files.getContentUri("external")
        val relative = Environment.DIRECTORY_DOCUMENTS + "/mtgcat"
        val existing = resolver.query(
            collection,
            arrayOf(MediaStore.MediaColumns._ID),
            "${MediaStore.MediaColumns.DISPLAY_NAME}=? AND ${MediaStore.MediaColumns.RELATIVE_PATH}=?",
            arrayOf("cards.yaml", "$relative/"),
            null,
        )
        val uri = existing?.use { c ->
            if (c.moveToFirst()) {
                android.content.ContentUris.withAppendedId(collection, c.getLong(0))
            } else null
        }
        val target = uri ?: resolver.insert(
            collection,
            ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, "cards.yaml")
                put(MediaStore.MediaColumns.MIME_TYPE, "text/yaml")
                put(MediaStore.MediaColumns.RELATIVE_PATH, relative)
            },
        ) ?: return
        resolver.openOutputStream(target, "wt")?.use { it.write(yaml.toByteArray(Charsets.UTF_8)) }
    }
}
