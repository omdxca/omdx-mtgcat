// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class YamlAndListTest {
    @Test
    fun quotesCollectorNumbersAndPunctuation() {
        assertEquals("\"71\"", YamlWriter.yamlScalar("71"))
        assertEquals("\"yes\"", YamlWriter.yamlScalar("yes"))
        assertEquals("Fog", YamlWriter.yamlScalar("Fog"))
        assertEquals("card", YamlWriter.yamlScalar("card"))
        val item = YamlWriter.yamlItem(
            linkedMapOf(
                "event" to "card",
                "name" to "Hymn to Tourach",
                "collector_number" to "38c",
                "set" to "fem",
            ),
        )
        assertTrue(item.startsWith("- event: card\n"))
        assertTrue(item.contains("  name: Hymn to Tourach\n"))
        assertTrue(item.contains("  collector_number: \"38c\"\n"))
        assertFalse(item.contains("---"))
    }

    @Test
    fun nestedPriceObjectMatchesMtgcatShape() {
        val rec = ScanRecord(
            id = 1,
            name = "Atmospheric Greenhouse",
            oracleId = "52c6afc6-aff1-46a8-b1ea-b183facec1ae",
            score = 0.882,
            ocrConf = 0.0,
            votes = 2,
            setInfo = SetInfo("eoe", "171", true, "exact"),
            scryfallUri = "https://scryfall.com/card/eoe/171/atmospheric-greenhouse",
            price = PriceReport(
                PriceScope.PRINT,
                listOf(PrintPrice("x", "eoe", "171", usd = 0.25, usdFoil = 0.23, eur = 0.17)),
                PriceOrigin("snapshot", "2026-12-09"),
            ),
            session = 1,
            ts = 1796872932.016,
        )
        val yaml = YamlWriter.yamlItem(rec.toYamlFields())
        assertTrue(yaml.contains("- event: card\n"))
        assertTrue(yaml.contains("  name: Atmospheric Greenhouse\n"))
        assertTrue(yaml.contains("  collector_number: \"171\"\n"))
        assertTrue(yaml.contains("  price:\n"))
        assertTrue(yaml.contains("    scope: print\n"))
        assertTrue(yaml.contains("    usd: 0.25\n"))
        assertTrue(yaml.contains("    price_source: snapshot\n"))
        assertTrue(yaml.contains("    snapshot_date: \"2026-12-09\"\n"))
        assertTrue(yaml.trimEnd().endsWith("ts: 1796872932.016") || yaml.contains("  ts: 1796872932.016"))
    }

    @Test
    fun duplicateSuppressionAndRunningTotal() {
        val list = ScanList()
        val price = PriceReport(PriceScope.PRINT, listOf(PrintPrice("x", "m10", "1", usd = 0.25)), PriceOrigin("snapshot", "2026-12-09"))
        fun rec(name: String, session: Long) = ScanRecord(
            id = 0, name = name, oracleId = "o", score = 1.0, ocrConf = 80.0, votes = 2,
            setInfo = SetInfo("m10", "1", true, "exact"), price = price, session = session, ts = 1.0,
        )
        val a = list.offer(rec("Fog", 1), 1000)
        assertEquals("Fog", a!!.name)
        val dup = list.offer(rec("Fog", 1), 1200)
        assertEquals(null, dup)
        assertEquals(1, list.size())
        val again = list.offer(rec("Fog", 2), 4000)
        assertEquals(2, again!!.quantity)
        assertEquals(1, list.size())
        list.offer(rec("Lightning Bolt", 3).copy(price = PriceReport(PriceScope.PRINT, listOf(PrintPrice("y", "msc", "806", usd = 1.50)))), 6000)
        assertEquals(2, list.size())
        assertEquals(0.25 * 2 + 1.50, list.runningTotalUsd(), 0.001)
        list.delete(again.id)
        assertEquals(1, list.size())
        val yaml = list.toYaml()
        assertTrue(yaml.startsWith("- event: card\n"))
        assertTrue(yaml.contains("Lightning Bolt"))
    }

    @Test
    fun catalogParserReadsScryfallLine() {
        val line = """
            {"name":"Lightning Bolt","oracle_id":"abc","lang":"en","layout":"normal","set":"msc","collector_number":"806","id":"cid","scryfall_uri":"https://scryfall.com/card/msc/806/lightning-bolt?utm_source=api","prices":{"usd":"1.50","usd_foil":"2.10"}}
        """.trimIndent()
        val parsed = CatalogParser.parseJsonl(sequenceOf(line))
        assertEquals(1, parsed.cards.size)
        assertEquals("Lightning Bolt", parsed.cards[0].name)
        assertEquals("card/msc/806/lightning-bolt", parsed.cards[0].uri)
        assertEquals(1.50, parsed.printings[0].usd!!, 0.001)
        val round = CatalogParser.loadPrintsJsonl(CatalogParser.printsToJsonl(parsed.printings))
        assertEquals("806", round[0].collectorNumber)
    }

    @Test
    fun linksMatchCliSearchSyntax() {
        assertEquals("!\"Hymn to Tourach\" s:fem cn:\"38c\"", Links.searchQuery("Hymn to Tourach", "fem", "38c"))
        assertEquals("https://scryfall.com/card/fem/38c", Links.cardUrl("fem", "38c"))
        assertEquals("fire-ice", Links.slug("Fire // Ice"))
    }
}
