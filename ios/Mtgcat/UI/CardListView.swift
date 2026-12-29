// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import SwiftUI

struct CardListView: View {
    @ObservedObject var store: ScanStore
    @State private var editing: ScannedCard?
    @State private var shareURL: URL?
    @State private var showShare = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack {
                        Text("Running total")
                        Spacer()
                        Text(String(format: "$%.2f", store.runningTotal)).bold()
                    }
                    Toggle("Skip duplicates", isOn: $store.uniqueOnly)
                }
                ForEach(store.cards) { card in
                    Button {
                        editing = card
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(card.name).font(.headline).foregroundStyle(.primary)
                            HStack {
                                if let set = card.set, let cn = card.collectorNumber {
                                    Text("\(set) #\(cn)\(card.setConfidence == "exact" ? "" : "?")")
                                }
                                Spacer()
                                Text(card.priceShort ?? card.priceText ?? "—")
                            }
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        }
                    }
                }
                .onDelete(perform: store.delete)
            }
            .navigationTitle("Scanned cards")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Export YAML") {
                        shareURL = try? store.exportURL()
                        showShare = shareURL != nil
                    }
                    .disabled(store.cards.isEmpty)
                }
            }
            .sheet(item: $editing) { card in
                EditCardView(card: card) { store.update($0) }
            }
            .sheet(isPresented: $showShare) {
                if let shareURL {
                    ShareSheet(items: [shareURL])
                }
            }
        }
    }
}

struct EditCardView: View {
    @State var card: ScannedCard
    var onSave: (ScannedCard) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                TextField("Name", text: $card.name)
                TextField("Set", text: Binding(get: { card.set ?? "" }, set: { card.set = $0.isEmpty ? nil : $0 }))
                TextField("Collector number", text: Binding(get: { card.collectorNumber ?? "" }, set: { card.collectorNumber = $0.isEmpty ? nil : $0 }))
                TextField("Price USD", text: Binding(
                    get: { card.priceUSD.map { String($0) } ?? "" },
                    set: { card.priceUSD = Double($0); card.priceShort = Double($0).map { String(format: "$%.2f", $0) } }
                ))
                .keyboardType(.decimalPad)
            }
            .navigationTitle("Edit card")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        if let set = card.set, let cn = card.collectorNumber, !set.isEmpty {
                            card.setConfidence = card.setConfidence ?? "exact"
                            card.setExact = card.setConfidence == "exact"
                            card.scryfall = Link.searchQuery(name: card.name, set: set, collectorNumber: cn)
                            card.scryfallURL = Link.cardURL(set: set, collectorNumber: cn)
                            card.scryfallURI = Link.printURL(set: set, collectorNumber: cn, name: card.name)
                        }
                        onSave(card)
                        dismiss()
                    }
                }
            }
        }
    }
}

struct ShareSheet: UIViewControllerRepresentable {
    var items: [Any]
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
