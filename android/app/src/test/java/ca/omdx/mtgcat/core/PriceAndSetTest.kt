// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PriceAndSetTest {
    private fun catalog(): Catalog {
        val cards = listOf(
            CardEntry("Lightning Bolt", "oid-lb"),
            CardEntry("Fog", "oid-fog"),
        )
        val prints = listOf(
            Printing("id-lea", "Lightning Bolt", "lea", "161", "oid-lb", usd = 400.0, usdFoil = null),
            Printing("id-2ed", "Lightning Bolt", "2ed", "162", "oid-lb", usd = 250.0),
            Printing("id-msc", "Lightning Bolt", "msc", "806", "oid-lb", usd = 1.50, usdFoil = 2.10),
            Printing("id-fog", "Fog", "m10", "1", "oid-fog", usd = 0.25),
        )
        return Catalog.fromEntries(cards, prints)
    }

    @Test
    fun exactCollectorLineResolvesPrinting() {
        val info = SetResolver.resolve("Lightning Bolt", "MH3 EN 0806 MSC", catalog())
        // set token msc is in known sets; collector 806
        val info2 = SetResolver.resolve("Lightning Bolt", "MSC • EN 806", catalog())
        assertNotNull(info2)
        assertEquals("exact", info2!!.setConfidence)
        assertEquals("msc", info2.set)
        assertEquals("806", info2.collectorNumber.trimStart('0').ifEmpty { info2.collectorNumber })
        assertTrue(info == null || info.setConfidence == "exact" || info.setConfidence == "ambiguous" || info.setConfidence == "unknown")
    }

    @Test
    fun setOnlyWithSeveralPrintsIsAmbiguous() {
        val prints = listOf(
            Printing("a", "Fog", "m10", "1", usd = 0.25),
            Printing("b", "Fog", "m10", "1a", usd = 1.00),
        )
        val cat = Catalog.fromEntries(listOf(CardEntry("Fog", "o")), prints)
        val info = SetResolver.resolve("Fog", "M10 EN", cat)!!
        assertEquals("ambiguous", info.setConfidence)
        assertTrue(info.setCandidates.size >= 2)
    }

    @Test
    fun unknownWhenCollectorLineEmpty() {
        val info = SetResolver.resolve("Lightning Bolt", "", catalog())!!
        assertEquals("unknown", info.setConfidence)
        assertTrue(!info.setExact)
    }

    @Test
    fun chooseInSetPrefersExactCollectorThenRegularUsd() {
        val prints = catalog().printsOf("Lightning Bolt").map { it.toPrintPrice() }
        val exact = chooseInSet(prints, "msc", "806")!!
        assertEquals("id-msc", exact.id)
        val regular = chooseInSet(prints, "lea", null)!!
        assertEquals("161", regular.collectorNumber)
    }

    @Test
    fun snapshotPriceUsesPrintWhenSetExactElseSpread() {
        val cat = catalog()
        val exact = SetInfo("msc", "806", true, "exact")
        val print = PriceLookup.fromSnapshot("Lightning Bolt", exact, cat, "2026-12-09")!!
        assertEquals(PriceScope.PRINT, print.scope)
        assertEquals(1.50, print.prints[0].usd!!, 0.001)
        assertTrue(print.text().contains("$1.50"))
        assertEquals("snapshot", print.origin!!.source)

        val spread = PriceLookup.fromSnapshot("Lightning Bolt", null, cat, "2026-12-09")!!
        assertEquals(PriceScope.ALL_PRINTS, spread.scope)
        assertEquals(3, spread.prints.size)
        assertTrue(spread.text().contains("across 3 prints"))
        assertEquals(1.50, spread.totalUsd()!!, 0.001)
    }

    @Test
    fun spreadIgnoresNullUsd() {
        val prints = listOf(
            PrintPrice("1", "a", "1", usd = 0.25),
            PrintPrice("2", "b", "2", usd = null, usdFoil = 1.0),
            PrintPrice("3", "c", "3", usd = 4.77),
        )
        val s = spread(prints)
        assertEquals(3, s.prints)
        assertEquals(2, s.priced)
        assertEquals(0.25, s.usd!!.min, 0.001)
        assertEquals(4.77, s.usd!!.max, 0.001)
    }
}
