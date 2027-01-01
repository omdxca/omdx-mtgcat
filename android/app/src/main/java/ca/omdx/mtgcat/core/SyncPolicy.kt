// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import java.net.URI

/** LAN sync rules: library YAML never goes over plain HTTP except to loopback. */
object SyncPolicy {
    fun isLoopback(host: String): Boolean {
        val h = host.lowercase().trim('[', ']')
        return h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "0:0:0:0:0:0:0:1"
    }

    fun parseHttpsBase(raw: String): URI {
        val trimmed = raw.trim().trimEnd('/')
        val withScheme = if ("://" in trimmed) trimmed else "https://$trimmed"
        val uri = URI(withScheme)
        val scheme = uri.scheme?.lowercase() ?: error("missing scheme")
        val host = uri.host ?: error("missing host")
        if (scheme == "http") {
            if (!isLoopback(host)) {
                error("library sync refuses plain HTTP to $host; use HTTPS (mtgcatweb :8443)")
            }
        } else if (scheme != "https") {
            error("unsupported scheme $scheme")
        }
        return uri
    }

    fun libraryUrl(base: URI): String {
        val port = if (base.port > 0) ":${base.port}" else ""
        return "${base.scheme}://${base.host}$port/api/library"
    }

    fun caHttpUrl(host: String, httpPort: Int = 8080): String = "http://$host:$httpPort/ca.crt"

    fun fingerprintSha256(der: ByteArray): String {
        val md = java.security.MessageDigest.getInstance("SHA-256")
        return md.digest(der).joinToString(":") { "%02X".format(it) }
    }

    fun fingerprintsMatch(a: String, b: String): Boolean =
        a.replace(":", "").equals(b.replace(":", ""), ignoreCase = true)
}
