// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.data

import android.content.Context
import ca.omdx.mtgcat.core.Catalog
import ca.omdx.mtgcat.core.CatalogParser
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URL
import java.util.zip.GZIPInputStream

data class CatalogMeta(
    val fetchedAt: Long,
    val sourceUpdatedAt: String,
    val nameCount: Int,
    val printCount: Int,
    val snapshotDate: String,
)

/**
 * On-device catalog derived from Scryfall `default_cards` bulk data.
 * Downloaded in-app, cached under filesDir, used offline afterwards.
 */
class CatalogStore(private val context: Context) {
    private val dir = File(context.filesDir, "catalog")
    private val namesFile = File(dir, "names-v1.jsonl")
    private val printsFile = File(dir, "prints-v1.jsonl")
    private val metaFile = File(dir, "meta.json")

    @Volatile
    var catalog: Catalog? = null
        private set

    @Volatile
    var meta: CatalogMeta? = null
        private set

    fun loadCached(): Catalog? {
        if (!namesFile.exists() || !printsFile.exists()) return null
        val cards = CatalogParser.loadNamesJsonl(namesFile.readText())
        val prints = CatalogParser.loadPrintsJsonl(printsFile.readText())
        val c = Catalog.fromEntries(cards, prints)
        catalog = c
        meta = readMeta()
        return c
    }

    fun readMeta(): CatalogMeta? {
        if (!metaFile.exists()) return null
        return try {
            val o = JSONObject(metaFile.readText())
            CatalogMeta(
                fetchedAt = o.optLong("fetched_at"),
                sourceUpdatedAt = o.optString("source_updated_at"),
                nameCount = o.optInt("count"),
                printCount = o.optInt("print_count"),
                snapshotDate = o.optString("snapshot_date"),
            )
        } catch (_: Exception) {
            null
        }
    }

    fun isFresh(nowMs: Long = System.currentTimeMillis()): Boolean {
        val m = meta ?: readMeta() ?: return false
        return nowMs / 1000 - m.fetchedAt < 24 * 3600 && namesFile.exists()
    }

    fun interface Progress {
        fun onProgress(stage: String, done: Long, total: Long)
    }

    /**
     * Download Scryfall default_cards (JSONL, gzip) and rebuild the local catalog.
     * Follows Scryfall API etiquette: User-Agent, Accept, bulk-data listing first.
     */
    fun update(force: Boolean, progress: Progress?): Catalog {
        if (!force && isFresh() && catalog != null) return catalog!!
        if (!force && isFresh()) {
            loadCached()?.let { return it }
        }
        progress?.onProgress("Looking up Scryfall bulk data", 0, 0)
        val listing = httpGet("https://api.scryfall.com/bulk-data")
        val data = JSONObject(listing).getJSONArray("data")
        var downloadUri: String? = null
        var updatedAt = ""
        for (i in 0 until data.length()) {
            val item = data.getJSONObject(i)
            if (item.optString("type") == "default_cards") {
                downloadUri = item.optString("jsonl_download_uri").ifEmpty { item.optString("download_uri") }
                updatedAt = item.optString("updated_at")
                break
            }
        }
        if (downloadUri.isNullOrEmpty()) error("Scryfall bulk listing has no default_cards file")
        progress?.onProgress("Downloading card data", 0, 0)
        dir.mkdirs()
        val tmpNames = File(dir, "names-v1.jsonl.tmp")
        val tmpPrints = File(dir, "prints-v1.jsonl.tmp")
        val conn = open(downloadUri)
        try {
            val raw = conn.inputStream
            val stream = if (downloadUri.endsWith(".gz") || conn.contentEncoding == "gzip") {
                GZIPInputStream(raw)
            } else raw
            val reader = BufferedReader(InputStreamReader(stream, Charsets.UTF_8), 1 shl 20)
            val lines = generateSequence { reader.readLine() }
            progress?.onProgress("Parsing printings", 0, 0)
            val parsed = CatalogParser.parseJsonl(lines)
            tmpNames.writeText(CatalogParser.namesToJsonl(parsed.cards))
            tmpPrints.writeText(CatalogParser.printsToJsonl(parsed.printings))
            val date = java.time.LocalDate.now().toString()
            val metaObj = JSONObject()
                .put("schema", 1)
                .put("source", "scryfall-default_cards")
                .put("source_updated_at", updatedAt)
                .put("fetched_at", System.currentTimeMillis() / 1000)
                .put("count", parsed.cards.size)
                .put("print_count", parsed.printings.size)
                .put("snapshot_date", date)
            File(dir, "meta.json.tmp").writeText(metaObj.toString(2))
            tmpNames.renameTo(namesFile)
            tmpPrints.renameTo(printsFile)
            File(dir, "meta.json.tmp").renameTo(metaFile)
            val c = Catalog.fromEntries(parsed.cards, parsed.printings)
            catalog = c
            meta = readMeta()
            progress?.onProgress("Ready: ${parsed.cards.size} cards, ${parsed.printings.size} printings", 1, 1)
            return c
        } finally {
            conn.disconnect()
        }
    }

    companion object {
        const val USER_AGENT = "mtgcat-android/0.1.0 (personal card scanner; ryanw@buzz)"

        fun open(url: String): HttpURLConnection {
            val conn = URL(url).openConnection() as HttpURLConnection
            conn.setRequestProperty("User-Agent", USER_AGENT)
            conn.setRequestProperty("Accept", "application/json")
            conn.connectTimeout = 20_000
            conn.readTimeout = 120_000
            conn.instanceFollowRedirects = true
            return conn
        }

        fun httpGet(url: String): String {
            val conn = open(url)
            try {
                val code = conn.responseCode
                val stream = if (code in 200..299) conn.inputStream else conn.errorStream
                val text = stream.bufferedReader().readText()
                if (code !in 200..299) error("HTTP $code from $url: ${text.take(200)}")
                return text
            } finally {
                conn.disconnect()
            }
        }
    }
}
