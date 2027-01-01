// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

data class SetCandidate(
    val set: String,
    val collectorNumber: String,
)

data class SetInfo(
    val set: String,
    val collectorNumber: String,
    val setExact: Boolean,
    val setConfidence: String,
    val setCandidates: List<SetCandidate> = emptyList(),
    val setResolvedBy: String? = null,
) {
    fun suffix(): String = when (setConfidence) {
        "exact" -> " ($set #$collectorNumber)"
        "ambiguous" -> {
            val others = setCandidates.drop(1).joinToString(", ") { "${it.set} #${it.collectorNumber}" }
            if (others.isEmpty()) " ($set #$collectorNumber?)" else " ($set #$collectorNumber or: $others)"
        }
        else -> " ($set #$collectorNumber?)"
    }
}

/**
 * Resolve a printing from OCR of the collector line.
 * A printing is chosen only when every other candidate is ruled out; a read that
 * contradicts every candidate leaves the set ambiguous or unknown.
 */
object SetResolver {
    private val SET_TOKEN = Regex("""\b([A-Za-z][A-Za-z0-9]{2,5})\b""")
    private val CN_TOKEN = Regex("""\b(\d{1,4}[A-Za-z]{0,3}|\d{1,4}/\d{1,4})\b""")
    private val LANG = setOf("en", "de", "fr", "it", "es", "pt", "jp", "ja", "cs", "ct", "kr", "ru", "ph")

    data class CollectorRead(
        val setCodes: List<String>,
        val collectorNumbers: List<String>,
        val raw: String,
    )

    fun parseCollectorLine(raw: String, knownSets: Set<String>): CollectorRead {
        val text = raw.replace('•', ' ').replace('·', ' ')
        val sets = ArrayList<String>()
        for (m in SET_TOKEN.findAll(text)) {
            val t = m.groupValues[1].lowercase()
            if (t in LANG) continue
            if (knownSets.isEmpty() || t in knownSets) {
                if (t !in sets) sets.add(t)
            }
        }
        val cns = ArrayList<String>()
        for (m in CN_TOKEN.findAll(text)) {
            var n = m.groupValues[1]
            if ('/' in n) n = n.substringBefore('/')
            val stripped = n.trimStart('0').ifEmpty { "0" }
            if (stripped !in cns) cns.add(stripped)
            if (n !in cns) cns.add(n)
        }
        return CollectorRead(sets, cns, raw)
    }

    private fun cnEquals(a: String, b: String): Boolean {
        if (a.equals(b, ignoreCase = true)) return true
        val as_ = a.trimStart('0').ifEmpty { "0" }
        val bs = b.trimStart('0').ifEmpty { "0" }
        return as_.equals(bs, ignoreCase = true)
    }

    private fun cnOcrEquals(read: String, printed: String): Boolean {
        if (cnEquals(read, printed)) return true
        fun fold(s: String) = s.lowercase()
            .replace('o', '0').replace('i', '1').replace('l', '1')
            .replace('s', '5').replace('b', '8').replace('z', '2')
        return fold(read.trimStart('0')) == fold(printed.trimStart('0'))
    }

    fun resolve(cardName: String, collectorOcr: String, catalog: Catalog): SetInfo? {
        val prints = catalog.printsOf(cardName)
        if (prints.isEmpty()) return null
        val read = parseCollectorLine(collectorOcr, catalog.setCodes)
        var candidates = prints
        if (read.setCodes.isNotEmpty()) {
            val bySet = candidates.filter { p -> read.setCodes.any { it.equals(p.set, true) } }
            if (bySet.isNotEmpty()) candidates = bySet
        }
        if (read.collectorNumbers.isNotEmpty()) {
            val byCn = candidates.filter { p -> read.collectorNumbers.any { cnOcrEquals(it, p.collectorNumber) } }
            if (byCn.isNotEmpty()) candidates = byCn
        }
        // A read that matches nothing leaves every printing of the name as candidates.
        if (candidates.size == prints.size && read.setCodes.isEmpty() && read.collectorNumbers.isEmpty()) {
            return unknownFrom(prints)
        }
        if (candidates.isEmpty()) return unknownFrom(prints)

        val distinct = candidates.distinctBy { it.set.lowercase() to it.collectorNumber.lowercase() }
        val best = pickBest(distinct)
        return if (distinct.size == 1) {
            SetInfo(
                set = best.set.lowercase(),
                collectorNumber = best.collectorNumber,
                setExact = true,
                setConfidence = "exact",
                setResolvedBy = "collector_line",
            )
        } else {
            val ordered = orderCandidates(distinct)
            SetInfo(
                set = ordered.first().set.lowercase(),
                collectorNumber = ordered.first().collectorNumber,
                setExact = false,
                setConfidence = "ambiguous",
                setCandidates = ordered.map { SetCandidate(it.set.lowercase(), it.collectorNumber) },
            )
        }
    }

    private fun unknownFrom(prints: List<Printing>): SetInfo {
        val ordered = orderCandidates(prints)
        val best = ordered.first()
        return if (ordered.size == 1) {
            SetInfo(best.set.lowercase(), best.collectorNumber, true, "exact")
        } else {
            SetInfo(
                set = best.set.lowercase(),
                collectorNumber = best.collectorNumber,
                setExact = false,
                setConfidence = "unknown",
                setCandidates = ordered.map { SetCandidate(it.set.lowercase(), it.collectorNumber) },
            )
        }
    }

    private fun pickBest(prints: List<Printing>): Printing = orderCandidates(prints).first()

    /** Prefer a regular (plain collector number) printing with a USD price, then lowest number. */
    fun orderCandidates(prints: List<Printing>): List<Printing> {
        fun num(p: Printing) = p.collectorNumber.takeWhile { it.isDigit() }.toLongOrNull() ?: Long.MAX_VALUE
        fun plain(p: Printing) = p.collectorNumber.all { it.isDigit() }
        return prints.sortedWith(
            compareBy<Printing> { if (plain(it)) 0 else 1 }
                .thenBy { if (it.usd != null) 0 else 1 }
                .thenBy { num(it) }
                .thenBy { it.collectorNumber }
                .thenBy { it.set },
        )
    }
}
