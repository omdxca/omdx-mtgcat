// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// One Oracle identity. JSON keys match `names-v1.jsonl` (`n`, `o`, `f`, `u`).
struct CardEntry: Codable, Equatable, Hashable {
    var name: String
    var oracleId: String
    var faces: [String]
    var uri: String?

    enum CodingKeys: String, CodingKey {
        case name = "n"
        case oracleId = "o"
        case faces = "f"
        case uri = "u"
    }

    init(name: String, oracleId: String, faces: [String] = [], uri: String? = nil) {
        self.name = name
        self.oracleId = oracleId
        self.faces = faces
        self.uri = uri
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        oracleId = try c.decodeIfPresent(String.self, forKey: .oracleId) ?? ""
        faces = try c.decodeIfPresent([String].self, forKey: .faces) ?? []
        uri = try c.decodeIfPresent(String.self, forKey: .uri)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(name, forKey: .name)
        try c.encode(oracleId, forKey: .oracleId)
        if !faces.isEmpty { try c.encode(faces, forKey: .faces) }
        try c.encodeIfPresent(uri, forKey: .uri)
    }
}

struct CardIdentity: Equatable, Hashable {
    var name: String
    var oracleId: String
    var face: String?
    var set: String?
}

struct Alias {
    var key: String
    var card: Int
    var face: String?
}

/// One printing from Scryfall `default_cards`.
struct Printing: Codable, Equatable, Hashable {
    var id: String
    var oracleId: String
    var name: String
    var set: String
    var collectorNumber: String
    var illustrationId: String
    var lang: String
    var usd: Double?
    var usdFoil: Double?
    var usdEtched: Double?
    var eur: Double?
    var eurFoil: Double?
    var tix: Double?

    var label: String { "\(set) #\(collectorNumber)" }

    var printPrice: PrintPrice {
        PrintPrice(
            id: id, set: set, collectorNumber: collectorNumber,
            usd: usd, usdFoil: usdFoil, usdEtched: usdEtched,
            eur: eur, eurFoil: eurFoil, tix: tix
        )
    }
}

/// Card-name catalog plus every printing, built from Scryfall bulk data.
final class Catalog {
    let cards: [CardEntry]
    let aliases: [Alias]
    let printings: [Printing]
    /// Lowercased card name -> printing indices.
    let printingsByName: [String: [Int]]
    let printingById: [String: Int]

    init(cards: [CardEntry], printings: [Printing] = []) {
        self.cards = cards
        self.printings = printings
        var aliases: [Alias] = []
        aliases.reserveCapacity(cards.count + 4096)
        var seen = Set<String>()
        for (i, c) in cards.enumerated() {
            let key = Normalize.foldConfusables(Normalize.normalize(c.name))
            if seen.insert(key).inserted {
                aliases.append(Alias(key: key, card: i, face: nil))
            }
        }
        for (i, c) in cards.enumerated() {
            for f in c.faces {
                let key = Normalize.foldConfusables(Normalize.normalize(f))
                if seen.insert(key).inserted {
                    aliases.append(Alias(key: key, card: i, face: f))
                }
            }
        }
        self.aliases = aliases
        var byName: [String: [Int]] = [:]
        var byId: [String: Int] = [:]
        for (i, p) in printings.enumerated() {
            byName[p.name.lowercased(), default: []].append(i)
            byId[p.id] = i
        }
        self.printingsByName = byName
        self.printingById = byId
    }

    var count: Int { cards.count }

    func identity(_ alias: Alias) -> CardIdentity {
        let c = cards[alias.card]
        return CardIdentity(name: c.name, oracleId: c.oracleId, face: alias.face, set: nil)
    }

    func entry(for id: CardIdentity) -> CardEntry? {
        if !id.oracleId.isEmpty, let e = cards.first(where: { $0.oracleId == id.oracleId }) { return e }
        return cards.first(where: { $0.name == id.name })
    }

    func cardURL(_ id: CardIdentity) -> String {
        if let u = entry(for: id)?.uri { return Link.expand(u) }
        return Link.searchURL(id.name)
    }

    func printings(named name: String) -> [Printing] {
        (printingsByName[name.lowercased()] ?? []).map { printings[$0] }
    }

    func printing(id: String) -> Printing? {
        printingById[id].map { printings[$0] }
    }

    /// Fixture catalog used by unit tests (same names as the Rust matcher tests).
    static func fixture() -> Catalog {
        let names = [
            "Lightning Bolt", "Lightning Helix", "Lightning Strike", "Strix Serenade", "Counterspell",
            "Fog", "Llanowar Elves", "Elvish Mystic", "Serra Angel", "Shivan Dragon", "Lim-Dûl's Vault",
            "Æther Vial", "Urza's Saga", "Counters", "Black Lotus", "Giant Growth", "Dark Ritual",
        ]
        var cards: [CardEntry] = names.enumerated().map { i, n in
            CardEntry(name: n, oracleId: "id-\(i)")
        }
        cards.append(CardEntry(
            name: "Emeritus of Conflict // Lightning Bolt",
            oracleId: "id-em",
            faces: ["Emeritus of Conflict", "Lightning Bolt"],
            uri: "card/mkm/1/emeritus-of-conflict-lightning-bolt"
        ))
        cards.append(CardEntry(name: "Fire // Ice", oracleId: "id-fi", faces: ["Fire", "Ice"]))
        cards.append(CardEntry(
            name: "Delver of Secrets // Insectile Aberration",
            oracleId: "id-dl",
            faces: ["Delver of Secrets", "Insectile Aberration"]
        ))
        let prints = [
            Printing(id: "bolt-lea", oracleId: "id-0", name: "Lightning Bolt", set: "lea", collectorNumber: "161", illustrationId: "art-lea", lang: "en", usd: 698.23, usdFoil: nil, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil),
            Printing(id: "bolt-m11a", oracleId: "id-0", name: "Lightning Bolt", set: "m11", collectorNumber: "149", illustrationId: "art-m11", lang: "en", usd: 1.50, usdFoil: 4.0, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil),
            Printing(id: "bolt-m11b", oracleId: "id-0", name: "Lightning Bolt", set: "m11", collectorNumber: "149s", illustrationId: "art-m11s", lang: "en", usd: nil, usdFoil: 9.0, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil),
            Printing(id: "bolt-m11c", oracleId: "id-0", name: "Lightning Bolt", set: "m11", collectorNumber: "150", illustrationId: "art-m11b", lang: "en", usd: 2.25, usdFoil: nil, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil),
            Printing(id: "strix-mh3", oracleId: "id-3", name: "Strix Serenade", set: "mh3", collectorNumber: "71", illustrationId: "art-strix", lang: "en", usd: 2.03, usdFoil: 3.03, usdEtched: nil, eur: 2.05, eurFoil: 2.88, tix: 0.02),
            Printing(id: "strix-sld", oracleId: "id-3", name: "Strix Serenade", set: "sld", collectorNumber: "5", illustrationId: "art-strix", lang: "en", usd: 1.85, usdFoil: 2.66, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil),
        ]
        return Catalog(cards: cards, printings: prints)
    }
}
