// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

/** One scanned card in the session list. */
data class ScanRecord(
    val id: Long,
    val name: String,
    val oracleId: String,
    val face: String? = null,
    val score: Double,
    val ocrConf: Double,
    val votes: Int,
    val setInfo: SetInfo? = null,
    val scryfallUri: String? = null,
    val price: PriceReport? = null,
    val quantity: Int = 1,
    val session: Long,
    val ts: Double,
    val reader: String = "mlkit",
    val method: String = "text",
    val orient: String = "upright",
) {
    fun displayName(): String {
        val set = setInfo?.suffix().orEmpty()
        return "$name$set"
    }

    fun lineUsd(): Double? = price?.totalUsd()?.let { it * quantity }

    fun toYamlFields(): LinkedHashMap<String, Any?> {
        val m = LinkedHashMap<String, Any?>()
        m["event"] = "card"
        m["name"] = name
        m["oracle_id"] = oracleId
        face?.let { m["face"] = it }
        m["score"] = score
        m["ocr_conf"] = ocrConf
        m["votes"] = votes
        m["reader"] = reader
        m["method"] = method
        setInfo?.let { si ->
            m["set"] = si.set
            m["collector_number"] = si.collectorNumber
            m["set_exact"] = si.setExact
            m["set_confidence"] = si.setConfidence
            if (si.setCandidates.isNotEmpty()) {
                m["set_candidates"] = si.setCandidates.map {
                    linkedMapOf("set" to it.set, "collector_number" to it.collectorNumber)
                }
            }
            si.setResolvedBy?.let { m["set_resolved_by"] = it }
            m["scryfall"] = Links.searchQuery(name, si.set, si.collectorNumber)
            m["scryfall_url"] = Links.cardUrl(si.set, si.collectorNumber)
        }
        scryfallUri?.let { m["scryfall_uri"] = it }
        m["orient"] = orient
        m["session"] = session
        if (quantity != 1) m["quantity"] = quantity
        price?.let { m["price"] = it.fields() }
        m["ts"] = ts
        return m
    }
}

/**
 * Duplicate suppression: the same printing (or name, when the set is not exact)
 * is not added again while it is still in view. After the card leaves, a later
 * scan of the same card increments quantity instead of adding a second row.
 */
class ScanList {
    private val items = ArrayList<ScanRecord>()
    private var nextId = 1L
    private var lastKey: String? = null
    private var lastSeenMs: Long = 0
    var absentMs: Long = 1500

    fun snapshot(): List<ScanRecord> = items.toList()

    fun size(): Int = items.size

    fun runningTotalUsd(): Double = items.mapNotNull { it.lineUsd() }.sum()

    fun uniqueCount(): Int = items.size

    fun keyOf(name: String, set: SetInfo?): String {
        val n = Normalize.normalize(name)
        return if (set != null && set.setExact && set.setConfidence == "exact") {
            "$n|${set.set.lowercase()}|${set.collectorNumber.lowercase()}"
        } else n
    }

    /**
     * Offer a newly recognized card. Returns the record that was added or updated,
     * or null when the sighting was suppressed as a duplicate still in view.
     */
    fun offer(record: ScanRecord, nowMs: Long): ScanRecord? {
        val key = keyOf(record.name, record.setInfo)
        if (key == lastKey && nowMs - lastSeenMs < absentMs) {
            lastSeenMs = nowMs
            return null
        }
        lastKey = key
        lastSeenMs = nowMs
        val existing = items.indexOfFirst { keyOf(it.name, it.setInfo) == key }
        if (existing >= 0) {
            val old = items[existing]
            val updated = old.copy(quantity = old.quantity + 1, ts = record.ts, price = record.price ?: old.price)
            items[existing] = updated
            return updated
        }
        val stored = record.copy(id = nextId++)
        items.add(stored)
        return stored
    }

    fun markAbsent(nowMs: Long) {
        if (lastKey != null && nowMs - lastSeenMs >= absentMs) {
            lastKey = null
        }
    }

    fun update(id: Long, transform: (ScanRecord) -> ScanRecord): ScanRecord? {
        val i = items.indexOfFirst { it.id == id }
        if (i < 0) return null
        val u = transform(items[i])
        items[i] = u
        return u
    }

    fun delete(id: Long): Boolean = items.removeAll { it.id == id }

    fun replaceAll(records: List<ScanRecord>) {
        items.clear()
        items.addAll(records)
        nextId = (records.maxOfOrNull { it.id } ?: 0L) + 1
    }

    fun toYaml(): String {
        val events = ArrayList<Map<String, Any?>>()
        for (item in items) {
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
