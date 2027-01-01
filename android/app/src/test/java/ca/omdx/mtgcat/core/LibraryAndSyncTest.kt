// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File

class LibraryAndSyncTest {
    private fun sample(): ScanRecord = ScanRecord(
        id = 1,
        name = "Fog",
        oracleId = "oid",
        score = 1.0,
        ocrConf = 80.0,
        votes = 2,
        setInfo = SetInfo("m10", "1", true, "exact"),
        price = PriceReport(PriceScope.PRINT, listOf(PrintPrice("x", "m10", "1", usd = 0.25)), PriceOrigin("snapshot", "2027-01-01")),
        quantity = 2,
        session = 1,
        ts = 1.0,
    )

    @Test
    fun yamlAutoSaveRoundTripAndDocumentsShape() {
        val rec = sample()
        val json = LibraryCodec.toJson(listOf(rec))
        val back = LibraryCodec.fromJson(json)
        assertEquals(1, back.size)
        assertEquals("Fog", back[0].name)
        assertEquals(2, back[0].quantity)
        val yaml = LibraryCodec.yamlOf(back)
        assertTrue(yaml.startsWith("- event: card\n"))
        assertEquals(2, yaml.split("- event: card").size - 1)
        val dir = File.createTempFile("mtgcat", "docs").apply { delete(); mkdirs() }
        val out = File(dir, "cards.yaml")
        out.writeText(yaml)
        assertTrue(out.readText().contains("name: Fog"))
        dir.deleteRecursively()
    }

    @Test
    fun syncRejectsPlainHttpToLan() {
        try {
            SyncPolicy.parseHttpsBase("http://192.168.8.232:8080")
            fail("should refuse LAN HTTP")
        } catch (e: IllegalStateException) {
            assertTrue(e.message!!.contains("HTTPS"))
        }
        val loop = SyncPolicy.parseHttpsBase("http://127.0.0.1:8443")
        assertEquals("127.0.0.1", loop.host)
        val https = SyncPolicy.parseHttpsBase("https://192.168.8.232:8443")
        assertEquals("https://192.168.8.232:8443/api/library", SyncPolicy.libraryUrl(https))
        assertEquals("http://192.168.8.232:8080/ca.crt", SyncPolicy.caHttpUrl("192.168.8.232"))
    }

    @Test
    fun fingerprintFormatMatchesMtgcatweb() {
        val fp = SyncPolicy.fingerprintSha256(byteArrayOf(1, 2, 3))
        assertEquals(32 * 3 - 1, fp.length)
        assertTrue(SyncPolicy.fingerprintsMatch(fp, fp.lowercase()))
    }
}
