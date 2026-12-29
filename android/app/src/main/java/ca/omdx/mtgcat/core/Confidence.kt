// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

/** Same defaults as mtgcat's title-read confidence rule. */
data class Confidence(
    val minScore: Float = 0.85f,
    val minMargin: Float = 0.06f,
    val minOcrConf: Float = 25f,
    val looseScore: Float = 0.72f,
    val looseMargin: Float = 0.15f,
)

const val LOOSE_MIN_OCR_CONF = 5f

fun isConfident(ocrConf: Float, m: MatchResult, c: Confidence = Confidence()): Boolean {
    val exact = m.score() >= 0.999f && m.margin() > 0f
    val strict = ocrConf >= c.minOcrConf && m.score() >= c.minScore && (m.margin() >= c.minMargin || exact)
    val letters = m.query.count { it.isLetter() }
    val loose = c.looseScore > 0f && m.score() >= c.looseScore && m.margin() >= c.looseMargin &&
        letters >= 8 && ocrConf >= LOOSE_MIN_OCR_CONF
    return m.best != null && (strict || loose)
}

fun isStrong(m: MatchResult): Boolean =
    m.score() >= 0.999f && m.margin() >= 0.06f
