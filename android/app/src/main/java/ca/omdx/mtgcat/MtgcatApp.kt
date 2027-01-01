// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat

import android.app.Application
import ca.omdx.mtgcat.core.ScanList
import ca.omdx.mtgcat.data.CatalogStore
import ca.omdx.mtgcat.data.LibraryStore
import ca.omdx.mtgcat.data.PairingStore
import ca.omdx.mtgcat.data.PriceService
import java.util.concurrent.Executors

class MtgcatApp : Application() {
    lateinit var catalogStore: CatalogStore
        private set
    lateinit var priceService: PriceService
        private set
    lateinit var libraryStore: LibraryStore
        private set
    lateinit var pairingStore: PairingStore
        private set
    val scanList = ScanList()
    private val io = Executors.newSingleThreadExecutor()

    @Volatile
    var catalogReady = false
        private set

    override fun onCreate() {
        super.onCreate()
        catalogStore = CatalogStore(this)
        priceService = PriceService(this, catalogStore)
        libraryStore = LibraryStore(this, scanList)
        pairingStore = PairingStore(this)
        libraryStore.load()
        io.execute {
            catalogStore.loadCached()
            catalogReady = catalogStore.catalog != null
        }
    }

    fun persistLibrary() {
        io.execute { libraryStore.persist() }
    }
}
