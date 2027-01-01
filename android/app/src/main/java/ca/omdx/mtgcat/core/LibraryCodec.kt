// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.json.JSONArray
import org.json.JSONObject

/** Persist the scanned-cards library as JSON (internal) and YAML (Documents / sync). */
object LibraryCodec {
    fun toJson(records: List<ScanRecord>): String {
        val arr = JSONArray()
        for (r in records) {
            val o = JSONObject()
            o.put("id", r.id)
            o.put("name", r.name)
            o.put("oracle_id", r.oracleId)
            r.face?.let { o.put("face", it) }
            o.put("score", r.score)
            o.put("ocr_conf", r.ocrConf)
            o.put("votes", r.votes)
            o.put("quantity", r.quantity)
            o.put("session", r.session)
            o.put("ts", r.ts)
            o.put("reader", r.reader)
            o.put("method", r.method)
            o.put("orient", r.orient)
            r.scryfallUri?.let { o.put("scryfall_uri", it) }
            r.setInfo?.let { si ->
                val s = JSONObject()
                s.put("set", si.set)
                s.put("collector_number", si.collectorNumber)
                s.put("set_exact", si.setExact)
                s.put("set_confidence", si.setConfidence)
                si.setResolvedBy?.let { s.put("set_resolved_by", it) }
                if (si.setCandidates.isNotEmpty()) {
                    val c = JSONArray()
                    for (x in si.setCandidates) {
                        c.put(JSONObject().put("set", x.set).put("collector_number", x.collectorNumber))
                    }
                    s.put("set_candidates", c)
                }
                o.put("set", s)
            }
            r.price?.let { p ->
                val po = JSONObject()
                for ((k, v) in p.fields()) {
                    when (v) {
                        null -> {}
                        is Map<*, *> -> po.put(k, JSONObject(v as Map<*, *>))
                        is List<*> -> {
                            val a = JSONArray()
                            for (item in v) {
                                if (item is Map<*, *>) a.put(JSONObject(item as Map<*, *>)) else a.put(item)
                            }
                            po.put(k, a)
                        }
                        else -> po.put(k, v)
                    }
                }
                o.put("price", po)
            }
            arr.put(o)
        }
        return arr.toString()
    }

    fun fromJson(text: String): List<ScanRecord> {
        if (text.isBlank()) return emptyList()
        val arr = JSONArray(text)
        val out = ArrayList<ScanRecord>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            val set = o.optJSONObject("set")?.let { s ->
                val cands = ArrayList<SetCandidate>()
                s.optJSONArray("set_candidates")?.let { a ->
                    for (j in 0 until a.length()) {
                        val c = a.getJSONObject(j)
                        cands.add(SetCandidate(c.optString("set"), c.optString("collector_number")))
                    }
                }
                SetInfo(
                    s.optString("set"),
                    s.optString("collector_number"),
                    s.optBoolean("set_exact"),
                    s.optString("set_confidence"),
                    cands,
                    s.optString("set_resolved_by").takeIf { it.isNotEmpty() },
                )
            }
            val price = o.optJSONObject("price")?.let { parsePrice(it) }
            out.add(
                ScanRecord(
                    id = o.optLong("id"),
                    name = o.getString("name"),
                    oracleId = o.optString("oracle_id"),
                    face = o.optString("face").takeIf { it.isNotEmpty() },
                    score = o.optDouble("score"),
                    ocrConf = o.optDouble("ocr_conf"),
                    votes = o.optInt("votes"),
                    setInfo = set,
                    scryfallUri = o.optString("scryfall_uri").takeIf { it.isNotEmpty() },
                    price = price,
                    quantity = o.optInt("quantity", 1).coerceAtLeast(1),
                    session = o.optLong("session"),
                    ts = o.optDouble("ts"),
                    reader = o.optString("reader", "mlkit"),
                    method = o.optString("method", "text"),
                    orient = o.optString("orient", "upright"),
                ),
            )
        }
        return out
    }

    private fun parsePrice(o: JSONObject): PriceReport {
        val scope = if (o.optString("scope") == "print") PriceScope.PRINT else PriceScope.ALL_PRINTS
        val prints = ArrayList<PrintPrice>()
        if (scope == PriceScope.PRINT) {
            fun d(k: String) = if (o.has(k) && !o.isNull(k)) o.getDouble(k) else null
            prints.add(
                PrintPrice(
                    o.optString("id"),
                    o.optString("set"),
                    o.optString("collector_number"),
                    d("usd"), d("usd_foil"), d("usd_etched"), d("eur"), d("eur_foil"), d("tix"),
                ),
            )
        } else {
            o.optJSONArray("prices")?.let { a ->
                for (i in 0 until a.length()) {
                    val e = a.getJSONObject(i)
                    fun d(k: String) = if (e.has(k) && !e.isNull(k)) e.getDouble(k) else null
                    prints.add(
                        PrintPrice(
                            e.optString("id"), e.optString("set"), e.optString("collector_number"),
                            d("usd"), d("usd_foil"), d("usd_etched"), d("eur"), d("eur_foil"), d("tix"),
                        ),
                    )
                }
            }
        }
        val origin = o.optString("price_source").takeIf { it.isNotEmpty() }?.let {
            PriceOrigin(it, o.optString("snapshot_date").takeIf { d -> d.isNotEmpty() })
        }
        return PriceReport(scope, prints, origin)
    }

    fun yamlOf(records: List<ScanRecord>): String {
        val events = ArrayList<Map<String, Any?>>()
        for (item in records) {
            val copies = item.quantity.coerceAtLeast(1)
            for (i in 0 until copies) {
                val fields = item.toYamlFields()
                fields.remove("quantity")
                events.add(fields)
            }
        }
        return YamlWriter.writeList(events)
    }
}
