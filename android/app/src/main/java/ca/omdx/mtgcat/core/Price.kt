// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

data class PrintPrice(
    val id: String,
    val set: String,
    val collectorNumber: String,
    val usd: Double? = null,
    val usdFoil: Double? = null,
    val usdEtched: Double? = null,
    val eur: Double? = null,
    val eurFoil: Double? = null,
    val tix: Double? = null,
)

fun Printing.toPrintPrice() = PrintPrice(id, set, collectorNumber, usd, usdFoil, usdEtched, eur, eurFoil, tix)

data class Range(val min: Double, val max: Double)

data class Spread(
    val prints: Int,
    val priced: Int,
    val usd: Range?,
    val usdFoil: Range?,
    val usdEtched: Range?,
    val eur: Range?,
    val eurFoil: Range?,
    val tix: Range?,
)

enum class PriceScope { PRINT, ALL_PRINTS }

data class PriceOrigin(val source: String, val snapshotDate: String? = null)

data class PriceReport(
    val scope: PriceScope,
    val prints: List<PrintPrice>,
    val origin: PriceOrigin? = null,
) {
    fun text(): String { return when (scope) {
        PriceScope.PRINT -> {
            val p = prints.firstOrNull() ?: return "no price found"
            val extra = buildList {
                p.usdFoil?.let { add("foil ${usd(it)}") }
                p.usdEtched?.let { add("etched ${usd(it)}") }
            }
            val extraStr = if (extra.isEmpty()) "" else " (${extra.joinToString(", ")})"
            when {
                p.usd != null -> "${usd(p.usd)}$extraStr"
                extra.isNotEmpty() -> "no USD price$extraStr"
                else -> "no price listed"
            }
        }
        PriceScope.ALL_PRINTS -> {
            if (prints.isEmpty()) return "no prints found"
            val s = spread(prints)
            val n = s.prints
            val across = "across $n print${if (n == 1) "" else "s"}"
            val extra = buildList {
                if (s.usd != null && s.priced != n) add("${s.priced} priced")
                s.usdFoil?.let { add("foil ${usdRange(it)}") }
                s.usdEtched?.let { add("etched ${usdRange(it)}") }
            }
            val extraStr = if (extra.isEmpty()) "" else " (${extra.joinToString(", ")})"
            when {
                s.usd != null -> "${usdRange(s.usd)} $across$extraStr"
                extra.isNotEmpty() -> "no USD price $across$extraStr"
                else -> "no price listed $across"
            }
        }
    }
    }

    /** USD amount used for the running total: printing usd, else foil, else spread min. */
    fun totalUsd(): Double? = when (scope) {
        PriceScope.PRINT -> prints.firstOrNull()?.let { it.usd ?: it.usdFoil ?: it.usdEtched }
        PriceScope.ALL_PRINTS -> spread(prints).usd?.min
            ?: spread(prints).usdFoil?.min
            ?: spread(prints).usdEtched?.min
    }

    fun fields(): LinkedHashMap<String, Any?> {
        val m = LinkedHashMap<String, Any?>()
        fun num(v: Double) = kotlin.math.round(v * 100.0) / 100.0
        fun put(k: String, v: Double?) {
            if (v != null) m[k] = num(v)
        }
        when (scope) {
            PriceScope.PRINT -> {
                m["scope"] = "print"
                prints.firstOrNull()?.let { p ->
                    m["set"] = p.set
                    m["collector_number"] = p.collectorNumber
                    put("usd", p.usd)
                    put("usd_foil", p.usdFoil)
                    put("usd_etched", p.usdEtched)
                    put("eur", p.eur)
                    put("eur_foil", p.eurFoil)
                    put("tix", p.tix)
                }
            }
            PriceScope.ALL_PRINTS -> {
                m["scope"] = "all_prints"
                val s = spread(prints)
                m["print_count"] = s.prints
                m["priced_count"] = s.priced
                fun putRange(prefix: String, r: Range?) {
                    if (r != null) {
                        m["${prefix}_min"] = num(r.min)
                        m["${prefix}_max"] = num(r.max)
                    }
                }
                putRange("usd", s.usd)
                putRange("usd_foil", s.usdFoil)
                putRange("usd_etched", s.usdEtched)
                putRange("eur", s.eur)
                putRange("eur_foil", s.eurFoil)
                putRange("tix", s.tix)
                m["prices"] = prints.map { p ->
                    LinkedHashMap<String, Any?>().apply {
                        put("set", p.set)
                        put("collector_number", p.collectorNumber)
                        put("id", p.id)
                        p.usd?.let { put("usd", num(it)) }
                        p.usdFoil?.let { put("usd_foil", num(it)) }
                        p.usdEtched?.let { put("usd_etched", num(it)) }
                        p.eur?.let { put("eur", num(it)) }
                        p.eurFoil?.let { put("eur_foil", num(it)) }
                        p.tix?.let { put("tix", num(it)) }
                    }
                }
            }
        }
        origin?.let {
            m["price_source"] = it.source
            it.snapshotDate?.let { d -> m["snapshot_date"] = d }
        }
        return m
    }
}

fun range(values: Iterable<Double?>): Range? {
    var r: Range? = null
    for (v in values) {
        if (v == null) continue
        r = if (r == null) Range(v, v) else Range(minOf(r.min, v), maxOf(r.max, v))
    }
    return r
}

fun spread(prints: List<PrintPrice>): Spread = Spread(
    prints = prints.size,
    priced = prints.count { it.usd != null },
    usd = range(prints.map { it.usd }),
    usdFoil = range(prints.map { it.usdFoil }),
    usdEtched = range(prints.map { it.usdEtched }),
    eur = range(prints.map { it.eur }),
    eurFoil = range(prints.map { it.eurFoil }),
    tix = range(prints.map { it.tix }),
)

fun usd(v: Double) = "$%.2f".format(v)

fun usdRange(r: Range): String =
    if (kotlin.math.abs(r.max - r.min) < 0.005) usd(r.min) else "${usd(r.min)}–${usd(r.max)}"

/**
 * The one printing to price for a matched set.
 * Exact collector number when known; otherwise the set's regular printing.
 */
fun chooseInSet(prints: List<PrintPrice>, set: String, collectorNumber: String?): PrintPrice? {
    val inset = prints.filter { it.set.equals(set, ignoreCase = true) }
    if (!collectorNumber.isNullOrEmpty()) {
        inset.firstOrNull { it.collectorNumber.equals(collectorNumber, ignoreCase = true) }?.let { return it }
    }
    fun num(p: PrintPrice) = p.collectorNumber.takeWhile { it.isDigit() }.toLongOrNull() ?: Long.MAX_VALUE
    fun plain(p: PrintPrice) = p.collectorNumber.all { it.isDigit() }
    val order = inset.sortedWith(compareBy<PrintPrice> { if (plain(it)) 0 else 1 }.thenBy { num(it) }.thenBy { it.collectorNumber })
    return order.firstOrNull { it.usd != null }
        ?: order.firstOrNull { it.usdFoil != null || it.usdEtched != null }
        ?: order.firstOrNull()
}

object PriceLookup {
    /**
     * Offline-first price: snapshot printings of this card, then the caller may
     * fall back to the network. Exact set -> that printing; otherwise the spread.
     */
    fun fromSnapshot(
        name: String,
        setInfo: SetInfo?,
        catalog: Catalog,
        snapshotDate: String?,
    ): PriceReport? {
        val prints = catalog.printsOf(name).map { it.toPrintPrice() }
        if (prints.isEmpty()) return null
        val origin = PriceOrigin("snapshot", snapshotDate)
        if (setInfo != null && setInfo.setExact && setInfo.setConfidence == "exact") {
            val chosen = chooseInSet(prints, setInfo.set, setInfo.collectorNumber) ?: return PriceReport(PriceScope.ALL_PRINTS, prints, origin)
            return PriceReport(PriceScope.PRINT, listOf(chosen), origin)
        }
        return PriceReport(PriceScope.ALL_PRINTS, prints, origin)
    }
}
