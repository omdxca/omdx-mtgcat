// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import java.text.Normalizer

/**
 * Text normalization shared by the catalog index and OCR output.
 * Matches mtgcat's `catalog::normalize`.
 */
object Normalize {
    fun foldAccents(s: String): String {
        val nfd = Normalizer.normalize(s, Normalizer.Form.NFD)
        val sb = StringBuilder(nfd.length)
        for (ch in nfd) {
            val type = Character.getType(ch)
            if (type == Character.NON_SPACING_MARK.toInt() ||
                type == Character.COMBINING_SPACING_MARK.toInt()
            ) {
                continue
            }
            when (ch) {
                'Æ', 'æ' -> sb.append("ae")
                'Œ', 'œ' -> sb.append("oe")
                'ß' -> sb.append("ss")
                'Ø', 'ø' -> sb.append('o')
                'Ð', 'ð' -> sb.append('d')
                'Þ', 'þ' -> sb.append("th")
                'Ł', 'ł' -> sb.append('l')
                else -> sb.append(ch)
            }
        }
        return sb.toString()
    }

    /** Lowercase, fold accents, non-alphanumeric runs become one space, trim. Apostrophes join words. */
    fun normalize(s: String): String {
        val folded = foldAccents(s).lowercase()
        val out = StringBuilder(folded.length)
        var space = false
        for (c in folded) {
            if (c in 'a'..'z' || c in '0'..'9') {
                if (space && out.isNotEmpty()) out.append(' ')
                space = false
                out.append(c)
            } else if (c == '\'') {
                // apostrophes join words: "Urza's" -> "urzas"
            } else {
                space = true
            }
        }
        return out.toString()
    }

    /** Fold characters OCR commonly confuses so they compare equal. */
    fun foldConfusables(s: String): String {
        val mapped = buildString(s.length) {
            for (c in s) {
                append(
                    when (c) {
                        '1', '|' -> 'l'
                        '0' -> 'o'
                        '5' -> 's'
                        '8' -> 'b'
                        else -> c
                    },
                )
            }
        }
        return mapped.replace("rn", "m")
    }

    /**
     * Clean an OCR line before matching: drop short junk tokens at the ends that
     * usually come from the frame edge or mana symbols ("| Lightning Bolt @ R").
     */
    fun cleanOcr(s: String): String {
        val n = normalize(s)
        val toks = n.split(' ').filter { it.isNotEmpty() }.toMutableList()
        fun junk(t: String) = t.length <= 1 || t.all { it.isDigit() }
        while (toks.size > 1 && junk(toks.last())) toks.removeAt(toks.lastIndex)
        while (toks.size > 1 && junk(toks.first())) toks.removeAt(0)
        return foldConfusables(toks.joinToString(" "))
    }
}
