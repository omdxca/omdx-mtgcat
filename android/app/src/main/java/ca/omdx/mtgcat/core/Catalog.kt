// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

/** One Oracle identity (canonical English card). */
data class CardEntry(
    val name: String,
    val oracleId: String,
    val faces: List<String> = emptyList(),
    /** Scryfall page path or URL, utm removed. */
    val uri: String? = null,
)

data class CardIdentity(
    val name: String,
    val oracleId: String,
    val face: String? = null,
    val set: String? = null,
)

data class Alias(
    val key: String,
    val card: Int,
    val face: String? = null,
)

/** One printing used for set matching and prices. */
data class Printing(
    val id: String,
    val name: String,
    val set: String,
    val collectorNumber: String,
    val oracleId: String = "",
    val usd: Double? = null,
    val usdFoil: Double? = null,
    val usdEtched: Double? = null,
    val eur: Double? = null,
    val eurFoil: Double? = null,
    val tix: Double? = null,
    /** Scryfall finishes, comma-separated: nonfoil,foil,etched. */
    val finishes: String = "",
)

class Catalog(
    val cards: List<CardEntry>,
    val aliases: List<Alias>,
    val printings: List<Printing> = emptyList(),
) {
    private val printsByName: Map<String, List<Printing>> =
        printings.groupBy { Normalize.normalize(it.name) }

    val setCodes: Set<String> = printings.map { it.set.lowercase() }.toSet()

    fun identity(alias: Alias): CardIdentity {
        val c = cards[alias.card]
        return CardIdentity(c.name, c.oracleId, alias.face, null)
    }

    fun entry(id: CardIdentity): CardEntry? =
        cards.firstOrNull { id.oracleId.isNotEmpty() && it.oracleId == id.oracleId }
            ?: cards.firstOrNull { it.name == id.name }

    fun printsOf(name: String): List<Printing> =
        printsByName[Normalize.normalize(name)].orEmpty()

    fun len(): Int = cards.size

    companion object {
        fun fromEntries(cards: List<CardEntry>, printings: List<Printing> = emptyList()): Catalog {
            val aliases = ArrayList<Alias>(cards.size + 4096)
            val seen = HashSet<String>()
            // Whole card names first, so "Lightning Bolt" wins over a face of another card.
            for ((i, c) in cards.withIndex()) {
                val key = Normalize.foldConfusables(Normalize.normalize(c.name))
                if (seen.add(key)) aliases.add(Alias(key, i, null))
            }
            for ((i, c) in cards.withIndex()) {
                for (f in c.faces) {
                    val key = Normalize.foldConfusables(Normalize.normalize(f))
                    if (seen.add(key)) aliases.add(Alias(key, i, f))
                }
            }
            return Catalog(cards, aliases, printings)
        }
    }
}
