// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat

import android.app.Application
import ca.omdx.mtgcat.core.ScanList
import ca.omdx.mtgcat.data.CatalogStore
import ca.omdx.mtgcat.data.PriceService

class MtgcatApp : Application() {
    lateinit var catalogStore: CatalogStore
        private set
    lateinit var priceService: PriceService
        private set
    val scanList = ScanList()

    override fun onCreate() {
        super.onCreate()
        catalogStore = CatalogStore(this)
        priceService = PriceService(this, catalogStore)
        catalogStore.loadCached()
    }
}
