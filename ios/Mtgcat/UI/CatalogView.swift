// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import SwiftUI

struct CatalogView: View {
    @ObservedObject var pipeline: ScanPipeline
    @State private var status = ""
    @State private var busy = false

    var body: some View {
        NavigationStack {
            Form {
                Section("On-device catalog") {
                    Text(pipeline.catalogStore.statusLine())
                    Text("Downloads Scryfall oracle_cards (names) and default_cards (printings and prices). Cached on the phone for offline scanning.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section {
                    Button(busy ? "Updating…" : "Download / update catalog") {
                        Task { await update(force: true) }
                    }
                    .disabled(busy)
                    if !status.isEmpty { Text(status).font(.caption) }
                }
                Section("About") {
                    Text("mtgcat for iPhone")
                    Text("Original mtgcat by Ryan Warren. This iPhone app is a modified version and is not the original CLI.")
                        .font(.caption)
                    Text("Card data from Scryfall. Prices can be stale; Scryfall refreshes them about once a day.")
                        .font(.caption)
                    Text("GNU Affero General Public License v3.0 only.")
                        .font(.caption)
                }
            }
            .navigationTitle("Catalog")
            .onAppear { status = pipeline.catalogStore.statusLine() }
        }
    }

    private func update(force: Bool) async {
        busy = true
        do {
            try await pipeline.catalogStore.update(force: force) { msg in
                Task { @MainActor in status = msg }
            }
            pipeline.reloadCatalog()
            status = pipeline.catalogStore.statusLine()
        } catch {
            status = error.localizedDescription
        }
        busy = false
    }
}
