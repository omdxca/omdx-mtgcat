// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.data

import android.content.Context
import ca.omdx.mtgcat.core.Catalog
import ca.omdx.mtgcat.core.CatalogParser
import ca.omdx.mtgcat.core.PriceLookup
import ca.omdx.mtgcat.core.PriceOrigin
import ca.omdx.mtgcat.core.PriceReport
import ca.omdx.mtgcat.core.PriceScope
import ca.omdx.mtgcat.core.PrintPrice
import ca.omdx.mtgcat.core.SetInfo
import ca.omdx.mtgcat.core.chooseInSet
import ca.omdx.mtgcat.core.toPrintPrice
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest

/**
 * Price lookup consistent with mtgcat: local snapshot first, 24 h disk cache,
 * then the Scryfall API when the network is available.
 */
class PriceService(context: Context, private val store: CatalogStore) {
    private val cacheDir = File(context.cacheDir, "prices").also { it.mkdirs() }
    private var lastRequestMs = 0L
    private var offlineUntilMs = 0L

    fun lookup(name: String, setInfo: SetInfo?, catalog: Catalog): PriceReport? {
        val snap = PriceLookup.fromSnapshot(name, setInfo, catalog, store.meta?.snapshotDate)
        if (snap != null && snap.prints.isNotEmpty()) return snap
        cached(name, setInfo)?.let { return it }
        if (System.currentTimeMillis() < offlineUntilMs) return snap
        return try {
            val live = fromApi(name, setInfo)
            if (live != null) writeCache(name, setInfo, live)
            live ?: snap
        } catch (_: Exception) {
            offlineUntilMs = System.currentTimeMillis() + 30_000
            snap
        }
    }

    private fun cacheKey(name: String, setInfo: SetInfo?): String {
        val raw = if (setInfo?.setExact == true) "$name|${setInfo.set}|${setInfo.collectorNumber}" else name
        val md = MessageDigest.getInstance("SHA-256").digest(raw.toByteArray())
        return md.joinToString("") { "%02x".format(it) }
    }

    private fun cached(name: String, setInfo: SetInfo?): PriceReport? {
        val f = File(cacheDir, cacheKey(name, setInfo) + ".json")
        if (!f.exists()) return null
        if (System.currentTimeMillis() - f.lastModified() > 24 * 3600_000L) return null
        return try {
            parseCached(JSONObject(f.readText()))
        } catch (_: Exception) {
            null
        }
    }

    private fun writeCache(name: String, setInfo: SetInfo?, report: PriceReport) {
        val o = JSONObject()
        o.put("scope", if (report.scope == PriceScope.PRINT) "print" else "all_prints")
        val arr = org.json.JSONArray()
        for (p in report.prints) {
            val e = JSONObject()
            e.put("id", p.id)
            e.put("set", p.set)
            e.put("collector_number", p.collectorNumber)
            p.usd?.let { e.put("usd", it) }
            p.usdFoil?.let { e.put("usd_foil", it) }
            p.usdEtched?.let { e.put("usd_etched", it) }
            p.eur?.let { e.put("eur", it) }
            p.eurFoil?.let { e.put("eur_foil", it) }
            p.tix?.let { e.put("tix", it) }
            arr.put(e)
        }
        o.put("prints", arr)
        File(cacheDir, cacheKey(name, setInfo) + ".json").writeText(o.toString())
    }

    private fun parseCached(o: JSONObject): PriceReport {
        val prints = ArrayList<PrintPrice>()
        val arr = o.getJSONArray("prints")
        for (i in 0 until arr.length()) {
            val e = arr.getJSONObject(i)
            fun d(k: String) = if (e.has(k) && !e.isNull(k)) e.getDouble(k) else null
            prints.add(
                PrintPrice(
                    e.optString("id"), e.optString("set"), e.optString("collector_number"),
                    d("usd"), d("usd_foil"), d("usd_etched"), d("eur"), d("eur_foil"), d("tix"),
                ),
            )
        }
        val scope = if (o.optString("scope") == "print") PriceScope.PRINT else PriceScope.ALL_PRINTS
        return PriceReport(scope, prints, PriceOrigin("api"))
    }

    private fun gate() {
        val now = System.currentTimeMillis()
        val wait = 100 - (now - lastRequestMs)
        if (wait > 0) Thread.sleep(wait)
        lastRequestMs = System.currentTimeMillis()
    }

    private fun fromApi(name: String, setInfo: SetInfo?): PriceReport? {
        val prints = ArrayList<PrintPrice>()
        val q = "!\"${name.replace("\\", "\\\\").replace("\"", "\\\"")}\""
        var url: String? = "https://api.scryfall.com/cards/search?q=${java.net.URLEncoder.encode(q, "UTF-8")}&unique=prints"
        var pages = 0
        while (url != null && pages < 12) {
            gate()
            val body = CatalogStore.httpGet(url)
            val obj = JSONObject(body)
            val data = obj.optJSONArray("data") ?: break
            for (i in 0 until data.length()) {
                val card = data.getJSONObject(i)
                val p = CatalogParser.parsePrinting(card) ?: continue
                prints.add(p.toPrintPrice())
            }
            url = if (obj.optBoolean("has_more")) obj.optString("next_page").ifEmpty { null } else null
            pages++
        }
        if (prints.isEmpty()) return null
        val origin = PriceOrigin("api")
        if (setInfo != null && setInfo.setExact && setInfo.setConfidence == "exact") {
            val chosen = chooseInSet(prints, setInfo.set, setInfo.collectorNumber)
            if (chosen != null) return PriceReport(PriceScope.PRINT, listOf(chosen), origin)
        }
        return PriceReport(PriceScope.ALL_PRINTS, prints, origin)
    }
}
