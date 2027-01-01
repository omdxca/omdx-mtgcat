// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

/**
 * Fuzzy matching of a noisy OCR string to a canonical card name.
 * Score is a normalized Damerau-Levenshtein similarity (1.0 = identical).
 */
data class Candidate(val id: CardIdentity, val score: Float)

data class MatchResult(
    val query: String,
    val best: Candidate?,
    val runnerUp: Float,
    val runnerUpName: String?,
) {
    fun score(): Float = best?.score ?: 0f
    fun margin(): Float = score() - runnerUp
}

object Matcher {
    private val OCR_PAIRS = arrayOf(
        'c' to 'e', 'c' to 't', 'e' to 'g', 'e' to 'q', 'i' to 'l', 'f' to 't', 'u' to 'v',
    )
    private const val OCR_RESCORE = 500

    fun damerauLevenshtein(a: String, b: String): Int {
        val ac = a.toCharArray()
        val bc = b.toCharArray()
        val n = ac.size
        val m = bc.size
        if (n == 0) return m
        if (m == 0) return n
        val dp = Array(n + 1) { IntArray(m + 1) }
        for (i in 0..n) dp[i][0] = i
        for (j in 0..m) dp[0][j] = j
        for (i in 1..n) {
            for (j in 1..m) {
                val cost = if (ac[i - 1] == bc[j - 1]) 0 else 1
                var v = minOf(dp[i - 1][j] + 1, dp[i][j - 1] + 1, dp[i - 1][j - 1] + cost)
                if (i > 1 && j > 1 && ac[i - 1] == bc[j - 2] && ac[i - 2] == bc[j - 1]) {
                    v = minOf(v, dp[i - 2][j - 2] + 1)
                }
                dp[i][j] = v
            }
        }
        return dp[n][m]
    }

    fun similarity(a: String, b: String): Float {
        val m = maxOf(a.length, b.length)
        if (m == 0) return 0f
        return 1f - damerauLevenshtein(a, b).toFloat() / m
    }

    private fun subCost(x: Char, y: Char): Float {
        if (x == y) return 0f
        if (OCR_PAIRS.any { (p, q) -> (p == x && q == y) || (p == y && q == x) }) return 0.5f
        return 1f
    }

    /** Damerau-Levenshtein (optimal string alignment) with cheaper OCR confusions. */
    fun ocrDistance(a: String, b: String): Float {
        val ac = a.toCharArray()
        val bc = b.toCharArray()
        val n = ac.size
        val m = bc.size
        val w = m + 1
        val rows = FloatArray(3 * w)
        for (j in 0..m) rows[j] = j.toFloat()
        for (i in 1..n) {
            val cur = (i % 3) * w
            val prev = ((i - 1) % 3) * w
            val prev2 = ((i + 1) % 3) * w
            rows[cur] = i.toFloat()
            for (j in 1..m) {
                var v = minOf(
                    rows[prev + j] + 1f,
                    rows[cur + j - 1] + 1f,
                    rows[prev + j - 1] + subCost(ac[i - 1], bc[j - 1]),
                )
                if (i > 1 && j > 1 && ac[i - 1] == bc[j - 2] && ac[i - 2] == bc[j - 1]) {
                    v = minOf(v, rows[prev2 + j - 2] + 1f)
                }
                rows[cur + j] = v
            }
        }
        return rows[(n % 3) * w + m]
    }

    fun ocrSimilarity(a: String, b: String): Float {
        val m = maxOf(a.length, b.length)
        if (m == 0) return 0f
        return 1f - ocrDistance(a, b) / m
    }

    fun score(query: String, key: String, prefixRule: Boolean, ocr: Boolean): Float {
        val sim: (String, String) -> Float = if (ocr) ::ocrSimilarity else ::similarity
        var full = sim(query, key)
        if (query.count { it == ' ' } != key.count { it == ' ' }) {
            val q = query.replace(" ", "")
            val k = key.replace(" ", "")
            full = maxOf(full, sim(q, k) - 0.01f)
        }
        val kl = key.length
        if (!prefixRule || query.length <= kl + 1 || kl < 4) return full
        var best = full
        val words = query.indices.filter { query[it] == ' ' }
        val total = words.size + 1
        for ((k, end) in words.withIndex()) {
            val dropped = total - (k + 1)
            val prefix = query.substring(0, end)
            if (prefix.length < kl * 0.7f || prefix.length > kl * 1.3f) continue
            var sp = sim(prefix, key)
            if (prefix.count { it == ' ' } != key.count { it == ' ' }) {
                sp = maxOf(sp, sim(prefix.replace(" ", ""), key.replace(" ", "")) - 0.01f)
            }
            val p = sp - 0.08f * dropped - 0.02f
            best = maxOf(best, p)
        }
        return best
    }

    fun bestMatches(catalog: Catalog, raw: String): MatchResult = matchImpl(catalog, raw, true)

    fun bestMatchesStrict(catalog: Catalog, raw: String): MatchResult = matchImpl(catalog, raw, false)

    private fun matchImpl(catalog: Catalog, raw: String, prefixRule: Boolean): MatchResult {
        val query = Normalize.cleanOcr(raw)
        if (query.length < 2) return MatchResult(query, null, 0f, null)
        val ql = query.length.toFloat()
        val scored = ArrayList<Pair<Float, Int>>()
        for ((i, a) in catalog.aliases.withIndex()) {
            val kl = a.key.length.toFloat()
            if (kl > ql && ql / kl < 0.55f) continue
            if (kl < ql * 0.4f) continue
            scored.add(score(query, a.key, prefixRule, false) to i)
        }
        if (prefixRule && scored.isNotEmpty()) {
            scored.sortByDescending { it.first }
            val k = minOf(OCR_RESCORE, scored.size)
            for (idx in 0 until k) {
                val i = scored[idx].second
                val s = maxOf(scored[idx].first, score(query, catalog.aliases[i].key, true, true))
                scored[idx] = s to i
            }
        }
        var best: Pair<Float, Int>? = null
        var second: Pair<Float, Int>? = null
        for ((s, i) in scored) {
            val a = catalog.aliases[i]
            val b = best
            if (b != null && s <= b.first) {
                if (catalog.aliases[b.second].card != a.card && (second == null || s > second.first)) {
                    second = s to i
                }
            } else {
                if (b != null && catalog.aliases[b.second].card != a.card) {
                    second = b
                }
                best = s to i
            }
        }
        val bestCand = best?.let { Candidate(catalog.identity(catalog.aliases[it.second]), it.first) }
        val runner = second?.first ?: 0f
        val runnerName = second?.let { catalog.cards[catalog.aliases[it.second].card].name }
        return MatchResult(query, bestCand, runner, runnerName)
    }
}
