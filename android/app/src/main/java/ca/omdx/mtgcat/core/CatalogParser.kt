// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.json.JSONArray
import org.json.JSONObject

/** Parse Scryfall bulk JSONL into names and printings. */
object CatalogParser {
    private val SKIP_LAYOUTS = setOf("art_series", "emblem", "vanguard", "planar", "scheme", "double_faced_token")
    private val TOKEN_LAYOUTS = setOf("token", "double_faced_token")

    fun keep(obj: JSONObject, includeTokens: Boolean): Boolean {
        val lang = obj.optString("lang", "en")
        if (lang.isNotEmpty() && lang != "en") return false
        val layout = obj.optString("layout", "")
        if (layout in TOKEN_LAYOUTS) return includeTokens
        return layout !in SKIP_LAYOUTS
    }

    fun parseName(obj: JSONObject, includeTokens: Boolean = false): CardEntry? {
        if (!keep(obj, includeTokens)) return null
        val name = obj.optString("name")
        if (name.isEmpty()) return null
        val faces = ArrayList<String>()
        val arr = obj.optJSONArray("card_faces")
        if (arr != null && arr.length() > 1) {
            for (i in 0 until arr.length()) {
                val n = arr.optJSONObject(i)?.optString("name").orEmpty()
                if (n.isNotEmpty()) faces.add(n)
            }
        }
        val uri = obj.optString("scryfall_uri").takeIf { it.isNotEmpty() }?.let { Links.shorten(it) }
        return CardEntry(name, obj.optString("oracle_id"), faces, uri)
    }

    fun money(prices: JSONObject?, key: String): Double? {
        if (prices == null || prices.isNull(key)) return null
        val v = prices.opt(key) ?: return null
        return when (v) {
            is Number -> v.toDouble()
            is String -> v.trim().toDoubleOrNull()
            else -> null
        }
    }

    fun parsePrinting(obj: JSONObject, includeTokens: Boolean = false): Printing? {
        if (!keep(obj, includeTokens)) return null
        val name = obj.optString("name")
        val id = obj.optString("id")
        if (name.isEmpty() || id.isEmpty()) return null
        val prices = obj.optJSONObject("prices")
        return Printing(
            id = id,
            name = name,
            set = obj.optString("set"),
            collectorNumber = obj.optString("collector_number"),
            oracleId = obj.optString("oracle_id"),
            usd = money(prices, "usd"),
            usdFoil = money(prices, "usd_foil"),
            usdEtched = money(prices, "usd_etched"),
            eur = money(prices, "eur"),
            eurFoil = money(prices, "eur_foil"),
            tix = money(prices, "tix"),
            finishes = finishesOf(obj),
        )
    }

    fun finishesOf(obj: JSONObject): String {
        val arr = obj.optJSONArray("finishes") ?: return ""
        val parts = ArrayList<String>(arr.length())
        for (i in 0 until arr.length()) {
            val s = arr.optString(i)
            if (s.isNotEmpty()) parts.add(s)
        }
        return parts.joinToString(",")
    }

    data class ParsedCatalog(
        val cards: List<CardEntry>,
        val printings: List<Printing>,
    )

    /**
     * Stream JSONL lines. Unique oracle names are kept from the first printing seen;
     * every English printing is kept for set matching and prices.
     */
    fun parseJsonl(lines: Sequence<String>, includeTokens: Boolean = false): ParsedCatalog {
        val cards = LinkedHashMap<String, CardEntry>()
        val printings = ArrayList<Printing>(120_000)
        for (raw in lines) {
            val line = raw.trim().trimEnd(',')
            if (line.isEmpty() || line == "[" || line == "]") continue
            val obj = try {
                JSONObject(line)
            } catch (_: Exception) {
                continue
            }
            val printing = parsePrinting(obj, includeTokens) ?: continue
            printings.add(printing)
            val name = parseName(obj, includeTokens) ?: continue
            cards.putIfAbsent(name.name, name)
        }
        val sorted = cards.values.sortedBy { it.name }
        return ParsedCatalog(sorted, printings)
    }

    fun namesToJsonl(cards: List<CardEntry>): String = buildString {
        for (c in cards) {
            val o = JSONObject()
            o.put("n", c.name)
            o.put("o", c.oracleId)
            if (c.faces.isNotEmpty()) o.put("f", JSONArray(c.faces))
            c.uri?.let { o.put("u", it) }
            append(o.toString()).append('\n')
        }
    }

    fun printsToJsonl(prints: List<Printing>): String = buildString {
        for (p in prints) {
            val o = JSONObject()
            o.put("id", p.id)
            o.put("n", p.name)
            o.put("s", p.set)
            o.put("c", p.collectorNumber)
            if (p.oracleId.isNotEmpty()) o.put("o", p.oracleId)
            p.usd?.let { o.put("usd", it) }
            p.usdFoil?.let { o.put("usd_foil", it) }
            p.usdEtched?.let { o.put("usd_etched", it) }
            p.eur?.let { o.put("eur", it) }
            p.eurFoil?.let { o.put("eur_foil", it) }
            p.tix?.let { o.put("tix", it) }
            append(o.toString()).append('\n')
        }
    }

    fun loadNamesJsonl(text: String): List<CardEntry> {
        val out = ArrayList<CardEntry>()
        for (line in text.lineSequence()) {
            if (line.isBlank()) continue
            val o = JSONObject(line)
            val faces = ArrayList<String>()
            o.optJSONArray("f")?.let { arr ->
                for (i in 0 until arr.length()) faces.add(arr.getString(i))
            }
            out.add(CardEntry(o.getString("n"), o.optString("o"), faces, o.optString("u").takeIf { it.isNotEmpty() }))
        }
        return out
    }

    fun loadPrintsJsonl(text: String): List<Printing> {
        val out = ArrayList<Printing>()
        for (line in text.lineSequence()) {
            if (line.isBlank()) continue
            val o = JSONObject(line)
            fun d(k: String) = if (o.has(k) && !o.isNull(k)) o.getDouble(k) else null
            out.add(
                Printing(
                    id = o.getString("id"),
                    name = o.getString("n"),
                    set = o.getString("s"),
                    collectorNumber = o.getString("c"),
                    oracleId = o.optString("o"),
                    usd = d("usd"),
                    usdFoil = d("usd_foil"),
                    usdEtched = d("usd_etched"),
                    eur = d("eur"),
                    eurFoil = d("eur_foil"),
                    tix = d("tix"),
                ),
            )
        }
        return out
    }
}
