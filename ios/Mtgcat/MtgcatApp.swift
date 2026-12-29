// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import SwiftUI

@main
struct MtgcatApp: App {
    @StateObject private var store = ScanStore()
    @StateObject private var catalogStoreHolder = CatalogStoreHolder()

    var body: some Scene {
        WindowGroup {
            RootView(store: store, catalogStore: catalogStoreHolder.store)
        }
    }
}

final class CatalogStoreHolder: ObservableObject {
    let store = CatalogStore()
}

struct RootView: View {
    @ObservedObject var store: ScanStore
    let catalogStore: CatalogStore
    @StateObject private var pipeline: ScanPipeline

    init(store: ScanStore, catalogStore: CatalogStore) {
        self.store = store
        self.catalogStore = catalogStore
        _pipeline = StateObject(wrappedValue: ScanPipeline(store: store, catalogStore: catalogStore))
    }

    var body: some View {
        TabView {
            ScanView(pipeline: pipeline, store: store)
                .tabItem { Label("Scan", systemImage: "camera.viewfinder") }
            CardListView(store: store)
                .tabItem { Label("Cards", systemImage: "list.bullet") }
            CatalogView(pipeline: pipeline)
                .tabItem { Label("Catalog", systemImage: "square.and.arrow.down") }
        }
        .onAppear { pipeline.reloadCatalog() }
    }
}
