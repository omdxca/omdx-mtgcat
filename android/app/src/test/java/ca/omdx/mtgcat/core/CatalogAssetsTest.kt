// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.util.zip.GZIPOutputStream

class CatalogAssetsTest {
    private fun gz(text: String): ByteArray {
        val bos = ByteArrayOutputStream()
        GZIPOutputStream(bos).bufferedWriter().use { it.write(text) }
        return bos.toByteArray()
    }

    @Test
    fun loadsGzippedTsvNamesAndPrints() {
        val names = "Lightning Bolt\toid-lb\t\tcard/msc/806/lightning-bolt\nFog\toid-fog\t\t\n"
        val prints = "cid\tLightning Bolt\tmsc\t806\toid-lb\tnonfoil,foil\t1.50\t2.10\t\t\t\t\n" +
            "fid\tFog\tm10\t1\toid-fog\tnonfoil\t0.25\t\t\t\t\t\n"
        val cat = CatalogAssets.load(ByteArrayInputStream(gz(names)), ByteArrayInputStream(gz(prints)))
        assertEquals(2, cat.len())
        assertEquals(2, cat.printings.size)
        assertEquals(1.50, cat.printsOf("Lightning Bolt")[0].usd!!, 0.001)
        assertEquals("nonfoil,foil", cat.printsOf("Lightning Bolt")[0].finishes)
        val m = Matcher.bestMatches(cat, "Lightnmg Bo1t")
        assertEquals("Lightning Bolt", m.best!!.id.name)
    }

    @Test
    fun bundledAssetsExistAndParse() {
        val root = java.io.File("src/main/assets/catalog")
        val names = java.io.File(root, "names.tsz")
        val prints = java.io.File(root, "prints.tsz")
        assertTrue("bundled names missing: ${names.absolutePath}", names.isFile)
        assertTrue(prints.isFile)
        val cat = CatalogAssets.load(names.inputStream(), prints.inputStream())
        assertTrue(cat.len() > 1000)
        assertTrue(cat.printings.size > cat.len())
        val bolt = Matcher.bestMatches(cat, "Lightning Bolt")
        assertEquals("Lightning Bolt", bolt.best!!.id.name)
        assertTrue(cat.printsOf("Lightning Bolt").isNotEmpty())
    }
}
