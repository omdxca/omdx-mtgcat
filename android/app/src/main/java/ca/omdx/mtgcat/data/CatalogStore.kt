// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.data

import android.content.Context
import ca.omdx.mtgcat.core.Catalog
import ca.omdx.mtgcat.core.CatalogAssets
import ca.omdx.mtgcat.core.CatalogParser
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URL
import java.util.zip.GZIPInputStream
import java.util.zip.GZIPOutputStream

data class CatalogMeta(
    val fetchedAt: Long,
    val sourceUpdatedAt: String,
    val nameCount: Int,
    val printCount: Int,
    val snapshotDate: String,
    val bundled: Boolean = false,
)

/**
 * Catalog + prices: bundled APK assets first, then an optional in-app update
 * cached under filesDir.
 */
class CatalogStore(private val context: Context) {
    private val dir = File(context.filesDir, "catalog")
    private val namesFile = File(dir, "names.tsv.gz")
    private val printsFile = File(dir, "prints.tsv.gz")
    private val metaFile = File(dir, "meta.json")

    @Volatile
    var catalog: Catalog? = null
        private set

    @Volatile
    var meta: CatalogMeta? = null
        private set

    fun loadCached(): Catalog? {
        if (namesFile.exists() && printsFile.exists()) {
            namesFile.inputStream().use { n ->
                printsFile.inputStream().use { p ->
                    val c = CatalogAssets.load(n, p)
                    catalog = c
                    meta = readMeta()
                    return c
                }
            }
        }
        return loadBundled()
    }

    fun loadBundled(): Catalog? {
        return try {
            context.assets.open("catalog/names.tsz").use { n ->
                context.assets.open("catalog/prints.tsz").use { p ->
                    val c = CatalogAssets.load(n, p)
                    catalog = c
                    meta = readBundledMeta()
                    c
                }
            }
        } catch (_: Exception) {
            null
        }
    }

    fun readMeta(): CatalogMeta? {
        if (metaFile.exists()) {
            parseMeta(metaFile.readText(), bundled = false)?.let { return it }
        }
        return readBundledMeta()
    }

    private fun readBundledMeta(): CatalogMeta? = try {
        parseMeta(context.assets.open("catalog/meta.json").bufferedReader().readText(), bundled = true)
    } catch (_: Exception) {
        null
    }

    private fun parseMeta(text: String, bundled: Boolean): CatalogMeta? = try {
        val o = JSONObject(text)
        CatalogMeta(
            fetchedAt = o.optLong("fetched_at", o.optLong("built_at_unix")),
            sourceUpdatedAt = o.optString("source_updated_at"),
            nameCount = o.optInt("count"),
            printCount = o.optInt("print_count"),
            snapshotDate = o.optString("snapshot_date"),
            bundled = bundled,
        )
    } catch (_: Exception) {
        null
    }

    fun isFresh(nowMs: Long = System.currentTimeMillis()): Boolean {
        val m = meta ?: readMeta() ?: return false
        if (m.bundled) return true
        return nowMs / 1000 - m.fetchedAt < 24 * 3600 && namesFile.exists()
    }

    fun interface Progress {
        fun onProgress(stage: String, done: Long, total: Long)
    }

    fun update(force: Boolean, progress: Progress?): Catalog {
        if (!force && isFresh() && catalog != null) return catalog!!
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
            writeTsvGz(File(dir, "names.tsv.gz.tmp"), namesTsv(parsed.cards))
            writeTsvGz(File(dir, "prints.tsv.gz.tmp"), printsTsv(parsed.printings))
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
            File(dir, "names.tsv.gz.tmp").renameTo(namesFile)
            File(dir, "prints.tsv.gz.tmp").renameTo(printsFile)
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

        fun namesTsv(cards: List<ca.omdx.mtgcat.core.CardEntry>): String = buildString {
            for (c in cards) {
                append(esc(c.name)).append('\t').append(esc(c.oracleId)).append('\t')
                    .append(esc(c.faces.joinToString("|"))).append('\t').append(esc(c.uri ?: "")).append('\n')
            }
        }

        fun printsTsv(prints: List<ca.omdx.mtgcat.core.Printing>): String = buildString {
            for (p in prints) {
                append(esc(p.id)).append('\t').append(esc(p.name)).append('\t').append(esc(p.set)).append('\t')
                    .append(esc(p.collectorNumber)).append('\t').append(esc(p.oracleId)).append('\t')
                    .append(esc(p.finishes)).append('\t')
                    .append(p.usd ?: "").append('\t').append(p.usdFoil ?: "").append('\t')
                    .append(p.usdEtched ?: "").append('\t').append(p.eur ?: "").append('\t')
                    .append(p.eurFoil ?: "").append('\t').append(p.tix ?: "").append('\n')
            }
        }

        private fun esc(s: String) = s.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n")

        private fun writeTsvGz(file: File, text: String) {
            GZIPOutputStream(file.outputStream()).bufferedWriter().use { it.write(text) }
        }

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
