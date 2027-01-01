// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.data

import android.content.Context
import ca.omdx.mtgcat.core.SyncPolicy
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManagerFactory

data class Pairing(
    val host: String,
    val httpsPort: Int = 8443,
    val httpPort: Int = 8080,
    val fingerprint: String,
    val caDer: ByteArray,
)

class PairingStore(context: Context) {
    private val file = File(context.filesDir, "pairing.json")
    private val caFile = File(context.filesDir, "mtgcatweb-ca.der")

    fun load(): Pairing? {
        if (!file.exists() || !caFile.exists()) return null
        return try {
            val o = JSONObject(file.readText())
            Pairing(
                host = o.getString("host"),
                httpsPort = o.optInt("https_port", 8443),
                httpPort = o.optInt("http_port", 8080),
                fingerprint = o.getString("fingerprint"),
                caDer = caFile.readBytes(),
            )
        } catch (_: Exception) {
            null
        }
    }

    fun save(p: Pairing) {
        caFile.writeBytes(p.caDer)
        file.writeText(
            JSONObject()
                .put("host", p.host)
                .put("https_port", p.httpsPort)
                .put("http_port", p.httpPort)
                .put("fingerprint", p.fingerprint)
                .toString(),
        )
    }
}

object SyncClient {
    /** Download the local CA over HTTP :8080 (certificate only, never the library). */
    fun fetchCa(host: String, httpPort: Int = 8080): ByteArray {
        val conn = URL(SyncPolicy.caHttpUrl(host, httpPort)).openConnection() as HttpURLConnection
        conn.connectTimeout = 8_000
        conn.readTimeout = 8_000
        conn.setRequestProperty("User-Agent", CatalogStore.USER_AGENT)
        try {
            if (conn.responseCode !in 200..299) error("CA download HTTP ${conn.responseCode}")
            return conn.inputStream.readBytes()
        } finally {
            conn.disconnect()
        }
    }

    fun pair(host: String, expectedFingerprint: String?, httpsPort: Int = 8443, httpPort: Int = 8080): Pairing {
        val der = fetchCa(host, httpPort)
        val fp = SyncPolicy.fingerprintSha256(der)
        if (!expectedFingerprint.isNullOrBlank() && !SyncPolicy.fingerprintsMatch(fp, expectedFingerprint)) {
            error("CA fingerprint mismatch: got $fp")
        }
        return Pairing(host, httpsPort, httpPort, fp, der)
    }

    fun uploadLibrary(pairing: Pairing, yaml: String): String {
        val base = SyncPolicy.parseHttpsBase("https://${pairing.host}:${pairing.httpsPort}")
        val url = SyncPolicy.libraryUrl(base)
        val ssl = sslContext(pairing.caDer)
        val conn = URL(url).openConnection() as HttpsURLConnection
        conn.sslSocketFactory = ssl.socketFactory
        conn.hostnameVerifier = javax.net.ssl.HostnameVerifier { hostname, _ ->
            hostname.equals(pairing.host, ignoreCase = true) || SyncPolicy.isLoopback(hostname)
        }
        conn.requestMethod = "POST"
        conn.doOutput = true
        conn.connectTimeout = 10_000
        conn.readTimeout = 20_000
        conn.setRequestProperty("User-Agent", CatalogStore.USER_AGENT)
        conn.setRequestProperty("Content-Type", "text/yaml; charset=utf-8")
        conn.setRequestProperty("Accept", "application/json")
        try {
            conn.outputStream.use { it.write(yaml.toByteArray(Charsets.UTF_8)) }
            val code = conn.responseCode
            val body = (if (code in 200..299) conn.inputStream else conn.errorStream)?.bufferedReader()?.readText().orEmpty()
            if (code !in 200..299) error("sync HTTP $code: ${body.take(200)}")
            return body
        } finally {
            conn.disconnect()
        }
    }

    private fun sslContext(caDer: ByteArray): SSLContext {
        val cf = CertificateFactory.getInstance("X.509")
        val cert = cf.generateCertificate(caDer.inputStream()) as X509Certificate
        val ks = KeyStore.getInstance(KeyStore.getDefaultType())
        ks.load(null)
        ks.setCertificateEntry("mtgcatweb-ca", cert)
        val tmf = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
        tmf.init(ks)
        val ctx = SSLContext.getInstance("TLS")
        ctx.init(null, tmf.trustManagers, null)
        return ctx
    }
}
