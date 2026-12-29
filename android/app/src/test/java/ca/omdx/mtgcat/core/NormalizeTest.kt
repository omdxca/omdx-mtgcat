// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Test

class NormalizeTest {
    @Test
    fun foldsAccentsAndPunctuation() {
        assertEquals("lim duls vault", Normalize.normalize("Lim-Dûl's Vault"))
        assertEquals("aether vial", Normalize.normalize("Æther Vial"))
        assertEquals("fire ice", Normalize.normalize("Fire // Ice"))
        assertEquals("urzas saga", Normalize.normalize("  Urza's   Saga "))
    }

    @Test
    fun stripsOcrJunk() {
        assertEquals("lightning bolt", Normalize.cleanOcr("| Lightning Bolt @ R"))
        assertEquals("bolt", Normalize.cleanOcr("Bo1t"))
        assertEquals("strix serenade", Normalize.cleanOcr("Strix Serenade 4"))
        assertEquals("fog", Normalize.cleanOcr("Fog"))
    }
}
