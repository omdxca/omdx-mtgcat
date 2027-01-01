// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

object Links {
    const val SITE = "https://scryfall.com/"

    fun stripUtm(url: String): String {
        val noFrag = url.substringBefore('#')
        val q = noFrag.indexOf('?')
        if (q < 0) return noFrag
        val base = noFrag.substring(0, q)
        val keep = noFrag.substring(q + 1).split('&').filter {
            it.isNotEmpty() && !it.lowercase().startsWith("utm_")
        }
        return if (keep.isEmpty()) base else "$base?${keep.joinToString("&")}"
    }

    fun shorten(uri: String): String {
        val u = stripUtm(uri)
        return if (u.startsWith(SITE)) u.removePrefix(SITE) else u
    }

    fun expand(stored: String): String =
        if (stored.startsWith("http://") || stored.startsWith("https://")) stored else "$SITE$stored"

    fun pct(s: String): String {
        val o = StringBuilder(s.length)
        for (b in s.toByteArray(Charsets.UTF_8)) {
            val c = b.toInt() and 0xff
            val ch = c.toChar()
            if (ch.isLetterOrDigit() && c < 128 || ch == '-' || ch == '_' || ch == '.' || ch == '~') {
                o.append(ch)
            } else {
                o.append("%%%02X".format(c))
            }
        }
        return o.toString()
    }

    fun slug(name: String): String {
        val o = StringBuilder()
        for (ch in Normalize.foldAccents(name)) {
            if (ch.isLetterOrDigit() && ch.code < 128) {
                o.append(ch.lowercaseChar())
            } else if (ch == '\'' || ch == '\u2019') {
                // Urza's -> urzas
            } else if (!o.endsWith("-")) {
                o.append('-')
            }
        }
        return o.toString().trim('-')
    }

    fun printUrl(set: String, collectorNumber: String, name: String): String {
        val s = slug(name)
        val base = "${SITE}card/${pct(set.lowercase())}/${pct(collectorNumber)}"
        return if (s.isEmpty()) base else "$base/$s"
    }

    fun cardUrl(set: String, collectorNumber: String): String =
        "${SITE}card/${pct(set.lowercase())}/${pct(collectorNumber)}"

    fun searchUrl(name: String): String =
        "${SITE}search?q=${pct("!\"${name.replace("\"", "\\\"")}\"")}"

    fun searchQuery(name: String, set: String, collectorNumber: String): String {
        val escaped = name.replace("\\", "\\\\").replace("\"", "\\\"")
        return "!\"$escaped\" s:$set cn:\"$collectorNumber\""
    }

    fun cardPage(catalog: Catalog, id: CardIdentity): String {
        val uri = catalog.entry(id)?.uri
        return if (uri != null) expand(uri) else searchUrl(id.name)
    }
}
