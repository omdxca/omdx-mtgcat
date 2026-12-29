// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

data class VoteConfig(
    val votesToPrint: Int = 3,
    val correctionMargin: Int = 2,
    val fastVotes: Int = 2,
)

sealed class VoteEvent {
    data class Card(val id: CardIdentity, val votes: Int) : VoteEvent()
    data class Corrected(val id: CardIdentity, val previous: String, val votes: Int, val previousVotes: Int) : VoteEvent()
}

/** Voting over confident reads of one physical card. */
class Voter(val cfg: VoteConfig = VoteConfig()) {
    private val tallies = ArrayList<Pair<CardIdentity, Int>>()
    private val strong = ArrayList<Pair<String, Int>>()
    private var emitted: String? = null

    fun reset() {
        tallies.clear()
        strong.clear()
        emitted = null
    }

    fun leader(): Pair<String, Int>? = tallies.firstOrNull()?.let { it.first.name to it.second }

    fun emitted(): String? = emitted

    private fun count(name: String): Int = tallies.firstOrNull { it.first.name == name }?.second ?: 0

    fun observeRead(id: CardIdentity, isStrong: Boolean): VoteEvent? {
        if (isStrong) {
            val i = strong.indexOfFirst { it.first == id.name }
            if (i >= 0) strong[i] = id.name to (strong[i].second + 1) else strong.add(id.name to 1)
        }
        val ti = tallies.indexOfFirst { it.first.name == id.name }
        if (ti >= 0) {
            tallies[ti] = id to (tallies[ti].second + 1)
        } else {
            tallies.add(id to 1)
        }
        tallies.sortByDescending { it.second }
        val top = tallies.first()
        val printed = emitted
        if (printed == null) {
            val strongCount = strong.firstOrNull { it.first == top.first.name }?.second ?: 0
            val others = tallies.any { it.first.name != top.first.name }
            val fast = cfg.fastVotes > 0 && strongCount >= cfg.fastVotes && !others
            if (top.second >= cfg.votesToPrint || fast) {
                emitted = top.first.name
                return VoteEvent.Card(top.first, top.second)
            }
            return null
        }
        if (top.first.name != printed && top.second >= cfg.votesToPrint &&
            top.second >= count(printed) + cfg.correctionMargin
        ) {
            val prevVotes = count(printed)
            emitted = top.first.name
            return VoteEvent.Corrected(top.first, printed, top.second, prevVotes)
        }
        return null
    }
}
