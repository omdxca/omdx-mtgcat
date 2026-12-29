// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation
import Combine

@MainActor
final class ScanStore: ObservableObject {
    @Published var cards: [ScannedCard] = []
    @Published var uniqueOnly = true

    private let url: URL

    init(url: URL? = nil) {
        if let url {
            self.url = url
        } else {
            let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
            let dir = base.appendingPathComponent("mtgcat", isDirectory: true)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            self.url = dir.appendingPathComponent("scans.json")
        }
        load()
    }

    var runningTotal: Double {
        cards.compactMap(\.priceUSD).reduce(0, +)
    }

    var uniqueCount: Int { cards.count }

    func add(_ card: ScannedCard) -> Bool {
        if uniqueOnly {
            let seen = Set(cards.map(\.uniqueKey))
            // Name-only keys cover every printing; an exact printing does not hide a different printing.
            let names = Set(cards.compactMap { c -> String? in
                if case .name(let n) = c.uniqueKey { return n }
                return nil
            })
            if Unique.isSeen(card.uniqueKey, seen: seen, names: names) { return false }
        }
        cards.append(card)
        save()
        return true
    }

    func update(_ card: ScannedCard) {
        if let i = cards.firstIndex(where: { $0.id == card.id }) {
            cards[i] = card
            save()
        }
    }

    func delete(at offsets: IndexSet) {
        cards.remove(atOffsets: offsets)
        save()
    }

    func delete(_ card: ScannedCard) {
        cards.removeAll { $0.id == card.id }
        save()
    }

    func replaceLast(session: Int, with card: ScannedCard) {
        if let i = cards.lastIndex(where: { $0.session == session }) {
            var c = card
            c.id = cards[i].id
            cards[i] = c
            save()
        }
    }

    func yaml() -> String { YAMLExport.document(cards) }

    func exportURL() throws -> URL {
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("cards.yaml")
        try yaml().write(to: tmp, atomically: true, encoding: .utf8)
        return tmp
    }

    private func load() {
        guard let data = try? Data(contentsOf: url) else { return }
        cards = (try? JSONDecoder().decode([ScannedCard].self, from: data)) ?? []
    }

    private func save() {
        if let data = try? JSONEncoder().encode(cards) {
            try? data.write(to: url, options: .atomic)
        }
    }
}
