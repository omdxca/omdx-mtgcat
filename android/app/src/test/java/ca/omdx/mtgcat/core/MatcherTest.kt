// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MatcherTest {
    companion object {
        fun fixture(): Catalog {
            val names = listOf(
                "Lightning Bolt", "Lightning Helix", "Lightning Strike", "Strix Serenade", "Counterspell",
                "Fog", "Llanowar Elves", "Elvish Mystic", "Serra Angel", "Shivan Dragon", "Lim-Dûl's Vault",
                "Æther Vial", "Urza's Saga", "Counters", "Black Lotus", "Giant Growth", "Dark Ritual",
            )
            val cards = names.mapIndexed { i, n -> CardEntry(n, "id-$i") }.toMutableList()
            cards.add(
                CardEntry(
                    "Emeritus of Conflict // Lightning Bolt",
                    "id-em",
                    listOf("Emeritus of Conflict", "Lightning Bolt"),
                    "card/mkm/1/emeritus-of-conflict-lightning-bolt",
                ),
            )
            cards.add(CardEntry("Fire // Ice", "id-fi", listOf("Fire", "Ice")))
            cards.add(CardEntry("Delver of Secrets // Insectile Aberration", "id-dl", listOf("Delver of Secrets", "Insectile Aberration")))
            return Catalog.fromEntries(cards)
        }
    }

    @Test
    fun ocrDistanceDiscountsConfusions() {
        assertEquals(0.0f, Matcher.ocrDistance("xyz", "xyz"), 0.001f)
        assertEquals(0.5f, Matcher.ocrDistance("essence", "gssence"), 0.001f)
        assertEquals(0.5f, Matcher.ocrDistance("filter", "filcer"), 0.001f)
    }

    @Test
    fun exactMatchScoresOne() {
        val m = Matcher.bestMatches(fixture(), "Lightning Bolt")
        assertEquals("Lightning Bolt", m.best!!.id.name)
        assertTrue(m.runnerUp < 1f)
    }

    @Test
    fun ocrTyposStillMatch() {
        val c = fixture()
        val cases = listOf(
            "Lightnmg Bo1t" to "Lightning Bolt",
            "Strix Serenacle" to "Strix Serenade",
            "Counterspel1" to "Counterspell",
            "Shivan Dragon ® 4" to "Shivan Dragon",
            "Lim-Dul's Vault" to "Lim-Dûl's Vault",
            "Counterspel" to "Counterspell",
            "SerraAngel" to "Serra Angel",
            "Aether Vial" to "Æther Vial",
        )
        for ((raw, want) in cases) {
            val m = Matcher.bestMatches(c, raw)
            assertEquals("raw $raw -> $m", want, m.best!!.id.name)
            assertTrue("$raw score ${m.score()}", m.score() > 0.8f)
        }
    }

    @Test
    fun trailingManaJunkUsesPrefixRule() {
        val m = Matcher.bestMatches(fixture(), "Serra Angel 3ww")
        assertEquals("Serra Angel", m.best!!.id.name)
        assertTrue(m.score() > 0.75f)
    }

    @Test
    fun cardNameBeatsIdenticalFaceName() {
        val m = Matcher.bestMatches(fixture(), "Lightning Bolt")
        assertEquals("Lightning Bolt", m.best!!.id.name)
    }

    @Test
    fun strictModeRejectsInventedSuffix() {
        val c = fixture()
        assertTrue(Matcher.bestMatches(c, "Serra Angel Golem").score() > 0.85f)
        assertTrue(Matcher.bestMatchesStrict(c, "Serra Angel Golem").score() < 0.75f)
    }

    @Test
    fun faceNamesMapToCanonical() {
        val m = Matcher.bestMatches(fixture(), "Delver of Secrets")
        val b = m.best!!
        assertEquals("Delver of Secrets // Insectile Aberration", b.id.name)
        assertEquals("Delver of Secrets", b.id.face)
    }

    @Test
    fun similarNamesHaveSmallMargin() {
        val c = fixture()
        val m = Matcher.bestMatches(c, "Lightning")
        assertTrue("$m", m.margin() < 0.1f)
        val clear = Matcher.bestMatches(c, "Lightning Bolt")
        assertTrue("$clear", clear.margin() > 0.2f)
    }

    @Test
    fun garbageScoresLow() {
        val c = fixture()
        assertTrue(Matcher.bestMatches(c, "xq zzkv wpt").score() < 0.5f)
        assertTrue(Matcher.bestMatches(c, "").best == null)
    }

    @Test
    fun confidenceRuleMatchesCliDefaults() {
        val c = fixture()
        val clear = Matcher.bestMatches(c, "Lightning Bolt")
        assertTrue(isConfident(90f, clear))
        val vague = Matcher.bestMatches(c, "Lightning")
        assertTrue(!isConfident(90f, vague))
    }
}
