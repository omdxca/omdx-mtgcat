// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import java.io.BufferedReader
import java.io.InputStream
import java.io.InputStreamReader
import java.util.zip.GZIPInputStream

/** Compact gzipped TSV catalog bundled in the APK (and written by in-app updates). */
object CatalogAssets {
    fun unescape(s: String): String {
        if ('\\' !in s) return s
        val o = StringBuilder(s.length)
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (c == '\\' && i + 1 < s.length) {
                when (s[i + 1]) {
                    't' -> o.append('\t')
                    'n' -> o.append('\n')
                    '\\' -> o.append('\\')
                    else -> o.append(s[i + 1])
                }
                i += 2
            } else {
                o.append(c)
                i++
            }
        }
        return o.toString()
    }

    fun splitTsv(line: String): List<String> {
        val out = ArrayList<String>(12)
        val cur = StringBuilder()
        var i = 0
        while (i < line.length) {
            val c = line[i]
            if (c == '\\' && i + 1 < line.length) {
                cur.append(c).append(line[i + 1])
                i += 2
            } else if (c == '\t') {
                out.add(unescape(cur.toString()))
                cur.setLength(0)
                i++
            } else {
                cur.append(c)
                i++
            }
        }
        out.add(unescape(cur.toString()))
        return out
    }

    private fun money(s: String): Double? = s.trim().takeIf { it.isNotEmpty() }?.toDoubleOrNull()

    fun loadNames(stream: InputStream): List<CardEntry> {
        val cards = ArrayList<CardEntry>(40_000)
        BufferedReader(InputStreamReader(maybeGunzip(stream), Charsets.UTF_8), 1 shl 16).use { r ->
            while (true) {
                val line = r.readLine() ?: break
                if (line.isEmpty()) continue
                val c = splitTsv(line)
                if (c.isEmpty() || c[0].isEmpty()) continue
                val faces = if (c.size > 2 && c[2].isNotEmpty()) c[2].split('|').filter { it.isNotEmpty() } else emptyList()
                val uri = c.getOrNull(3)?.takeIf { it.isNotEmpty() }
                cards.add(CardEntry(c[0], c.getOrElse(1) { "" }, faces, uri))
            }
        }
        return cards
    }

    fun loadPrints(stream: InputStream): List<Printing> {
        val prints = ArrayList<Printing>(120_000)
        BufferedReader(InputStreamReader(maybeGunzip(stream), Charsets.UTF_8), 1 shl 16).use { r ->
            while (true) {
                val line = r.readLine() ?: break
                if (line.isEmpty()) continue
                val c = splitTsv(line)
                if (c.size < 4) continue
                prints.add(
                    Printing(
                        id = c[0],
                        name = c[1],
                        set = c[2],
                        collectorNumber = c[3],
                        oracleId = c.getOrElse(4) { "" },
                        finishes = c.getOrElse(5) { "" },
                        usd = money(c.getOrElse(6) { "" }),
                        usdFoil = money(c.getOrElse(7) { "" }),
                        usdEtched = money(c.getOrElse(8) { "" }),
                        eur = money(c.getOrElse(9) { "" }),
                        eurFoil = money(c.getOrElse(10) { "" }),
                        tix = money(c.getOrElse(11) { "" }),
                    ),
                )
            }
        }
        return prints
    }

    fun load(names: InputStream, prints: InputStream): Catalog =
        Catalog.fromEntries(loadNames(names), loadPrints(prints))

    private fun maybeGunzip(stream: InputStream): InputStream {
        val buffered = if (stream.markSupported()) stream else stream.buffered()
        buffered.mark(2)
        val b0 = buffered.read()
        val b1 = buffered.read()
        buffered.reset()
        return if (b0 == 0x1f && b1 == 0x8b) GZIPInputStream(buffered) else buffered
    }
}
