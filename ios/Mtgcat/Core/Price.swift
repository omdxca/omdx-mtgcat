// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Prices of one printing. Port of `src/price.rs`.
struct PrintPrice: Codable, Equatable {
    var id: String
    var set: String
    var collectorNumber: String
    var usd: Double?
    var usdFoil: Double?
    var usdEtched: Double?
    var eur: Double?
    var eurFoil: Double?
    var tix: Double?

    enum CodingKeys: String, CodingKey {
        case id, set
        case collectorNumber = "collector_number"
        case usd, usdFoil = "usd_foil", usdEtched = "usd_etched"
        case eur, eurFoil = "eur_foil", tix
    }
}

enum PriceLookup: Equatable {
    case print(String)
    case name(String)
    case set(name: String, set: String, collectorNumber: String?)
}

struct PriceRange: Equatable {
    var min: Double
    var max: Double
}

struct Spread: Equatable {
    var prints: Int
    var priced: Int
    var usd: PriceRange?
    var usdFoil: PriceRange?
    var usdEtched: PriceRange?
    var eur: PriceRange?
    var eurFoil: PriceRange?
    var tix: PriceRange?
}

enum PriceScope: String, Equatable {
    case print
    case allPrints = "all_prints"
}

enum PriceOrigin: Equatable {
    case snapshot(date: String)
    case api
    case cache

    var name: String {
        switch self {
        case .snapshot: return "snapshot"
        case .api, .cache: return "api"
        }
    }

    var snapshotDate: String? {
        if case .snapshot(let d) = self { return d }
        return nil
    }
}

struct PriceReport: Equatable {
    var scope: PriceScope
    var prints: [PrintPrice]
    var origin: PriceOrigin?

    func text() -> String {
        switch scope {
        case .print:
            guard let p = prints.first else { return "no price found" }
            var extra: [String] = []
            if let f = p.usdFoil { extra.append("foil \(usd(f))") }
            if let e = p.usdEtched { extra.append("etched \(usd(e))") }
            let extraS = extra.isEmpty ? "" : " (\(extra.joined(separator: ", ")))"
            switch (p.usd, extra.isEmpty) {
            case (let u?, _): return "\(usd(u))\(extraS)"
            case (nil, false): return "no USD price\(extraS)"
            case (nil, true): return "no price listed"
            }
        case .allPrints:
            if prints.isEmpty { return "no prints found" }
            let s = PriceMath.spread(prints)
            let n = s.prints
            let across = "across \(n) print\(n == 1 ? "" : "s")"
            var extra: [String] = []
            if s.usd != nil && s.priced != n { extra.append("\(s.priced) priced") }
            if let r = s.usdFoil { extra.append("foil \(usdRange(r))") }
            if let r = s.usdEtched { extra.append("etched \(usdRange(r))") }
            let extraS = extra.isEmpty ? "" : " (\(extra.joined(separator: ", ")))"
            switch s.usd {
            case let r?: return "\(usdRange(r)) \(across)\(extraS)"
            case nil where !extra.isEmpty: return "no USD price \(across)\(extraS)"
            case nil: return "no price listed \(across)"
            }
        }
    }

    func shortUSD() -> String {
        func range(_ r: PriceRange) -> String {
            abs(r.max - r.min) < 0.005 ? usd(r.min) : "\(usd(r.min))-\(usd(r.max))"
        }
        switch scope {
        case .print:
            guard let p = prints.first else { return "no price" }
            if let u = p.usd { return usd(u) }
            if let f = p.usdFoil { return "foil \(usd(f))" }
            if let e = p.usdEtched { return "etched \(usd(e))" }
            return "no price"
        case .allPrints:
            let s = PriceMath.spread(prints)
            if let r = s.usd { return range(r) }
            if let f = s.usdFoil { return "foil \(range(f))" }
            return "no price"
        }
    }

    /// USD amount used for the running total: printing USD, else foil, else the low end of a spread.
    func totalUSD() -> Double? {
        switch scope {
        case .print:
            guard let p = prints.first else { return nil }
            return p.usd ?? p.usdFoil ?? p.usdEtched
        case .allPrints:
            return PriceMath.spread(prints).usd?.min
        }
    }

    func fields() -> [String: YamlValue] {
        var m: [String: YamlValue] = [:]
        func num(_ v: Double) -> YamlValue { .double((v * 100).rounded() / 100) }
        func put(_ k: String, _ v: Double?) {
            if let v { m[k] = num(v) }
        }
        switch scope {
        case .print:
            m["scope"] = .string("print")
            if let p = prints.first {
                m["set"] = .string(p.set)
                m["collector_number"] = .string(p.collectorNumber)
                put("usd", p.usd)
                put("usd_foil", p.usdFoil)
                put("usd_etched", p.usdEtched)
                put("eur", p.eur)
                put("eur_foil", p.eurFoil)
                put("tix", p.tix)
            }
        case .allPrints:
            m["scope"] = .string("all_prints")
            let s = PriceMath.spread(prints)
            m["print_count"] = .int(s.prints)
            m["priced_count"] = .int(s.priced)
            let ranges: [(String, PriceRange?)] = [
                ("usd", s.usd), ("usd_foil", s.usdFoil), ("usd_etched", s.usdEtched),
                ("eur", s.eur), ("eur_foil", s.eurFoil), ("tix", s.tix),
            ]
            for (k, r) in ranges {
                if let r {
                    m["\(k)_min"] = num(r.min)
                    m["\(k)_max"] = num(r.max)
                }
            }
            m["prices"] = .array(prints.map { p in
                var e: [String: YamlValue] = [
                    "set": .string(p.set),
                    "collector_number": .string(p.collectorNumber),
                    "id": .string(p.id),
                ]
                if let v = p.usd { e["usd"] = num(v) }
                if let v = p.usdFoil { e["usd_foil"] = num(v) }
                if let v = p.usdEtched { e["usd_etched"] = num(v) }
                if let v = p.eur { e["eur"] = num(v) }
                if let v = p.eurFoil { e["eur_foil"] = num(v) }
                if let v = p.tix { e["tix"] = num(v) }
                return .object(e)
            })
        }
        if let o = origin {
            m["price_source"] = .string(o.name)
            if let d = o.snapshotDate { m["snapshot_date"] = .string(d) }
        }
        return m
    }
}

enum PriceMath {
    static func money(_ v: Any?) -> Double? {
        switch v {
        case let s as String: return Double(s.trimmingCharacters(in: .whitespaces))
        case let n as Double: return n
        case let n as Int: return Double(n)
        case let n as NSNumber: return n.doubleValue
        default: return nil
        }
    }

    static func parseCard(_ v: [String: Any]) -> PrintPrice? {
        guard let id = v["id"] as? String else { return nil }
        let p = v["prices"] as? [String: Any]
        func g(_ k: String) -> Double? { money(p?[k]) }
        return PrintPrice(
            id: id,
            set: v["set"] as? String ?? "",
            collectorNumber: v["collector_number"] as? String ?? "",
            usd: g("usd"), usdFoil: g("usd_foil"), usdEtched: g("usd_etched"),
            eur: g("eur"), eurFoil: g("eur_foil"), tix: g("tix")
        )
    }

    static func parseList(_ v: [String: Any]) -> (prints: [PrintPrice], next: String?) {
        let data = v["data"] as? [[String: Any]] ?? []
        let cards = data.compactMap(parseCard)
        let more = v["has_more"] as? Bool ?? false
        let next = more ? v["next_page"] as? String : nil
        return (cards, next)
    }

    static func exactNameQuery(_ name: String) -> String {
        "!\"\(name.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\""))\""
    }

    static func range(_ values: [Double?]) -> PriceRange? {
        let xs = values.compactMap { $0 }
        guard let first = xs.first else { return nil }
        return PriceRange(min: xs.min() ?? first, max: xs.max() ?? first)
    }

    static func spread(_ prints: [PrintPrice]) -> Spread {
        Spread(
            prints: prints.count,
            priced: prints.filter { $0.usd != nil }.count,
            usd: range(prints.map(\.usd)),
            usdFoil: range(prints.map(\.usdFoil)),
            usdEtched: range(prints.map(\.usdEtched)),
            eur: range(prints.map(\.eur)),
            eurFoil: range(prints.map(\.eurFoil)),
            tix: range(prints.map(\.tix))
        )
    }

    /// The one printing to price for a matched set.
    static func chooseInSet(_ prints: [PrintPrice], set: String, collectorNumber: String?) -> PrintPrice? {
        let inset = prints.filter { $0.set.caseInsensitiveCompare(set) == .orderedSame }
        if let cn = collectorNumber, !cn.isEmpty,
           let p = inset.first(where: { $0.collectorNumber.caseInsensitiveCompare(cn) == .orderedSame }) {
            return p
        }
        func num(_ p: PrintPrice) -> UInt64 {
            UInt64(p.collectorNumber.prefix(while: { $0.isNumber })) ?? UInt64.max
        }
        func plain(_ p: PrintPrice) -> Bool { p.collectorNumber.allSatisfy(\.isNumber) }
        let order = inset.sorted { a, b in
            let ka = (!plain(a), num(a), a.collectorNumber)
            let kb = (!plain(b), num(b), b.collectorNumber)
            if ka.0 != kb.0 { return !ka.0 && kb.0 }
            if ka.1 != kb.1 { return ka.1 < kb.1 }
            return ka.2 < kb.2
        }
        return order.first(where: { $0.usd != nil })
            ?? order.first(where: { $0.usdFoil != nil || $0.usdEtched != nil })
            ?? order.first
    }

    static func narrow(_ lookup: PriceLookup, prints: [PrintPrice]) -> [PrintPrice] {
        switch lookup {
        case .set(_, let set, let cn):
            return chooseInSet(prints, set: set, collectorNumber: cn).map { [$0] } ?? []
        default:
            return prints
        }
    }

    static func lookupFor(name: String, printId: String?) -> PriceLookup {
        if let id = printId { return .print(id) }
        return .name(name)
    }

    /// Price lookup for a scanned card: exact printing, else a set whose candidates share one set,
    /// else the spread over every printing.
    static func lookup(for card: ScannedCard) -> PriceLookup {
        if card.setConfidence == "exact", let id = card.printingId, !id.isEmpty {
            return .print(id)
        }
        if card.setConfidence == "ambiguous", let set = card.set, !set.isEmpty, oneSet(card.setCandidates) {
            if let id = card.printingId, !id.isEmpty,
               card.setCandidates.isEmpty || card.setCandidates.contains("\(set) #\(card.collectorNumber ?? "")") {
                return .print(id)
            }
            return .set(name: card.name, set: set, collectorNumber: card.collectorNumber)
        }
        return .name(card.name)
    }

    static func oneSet(_ cands: [String]) -> Bool {
        guard let first = cands.first else { return false }
        let setOf = { (c: String) in c.split(separator: "#").first.map { $0.trimmingCharacters(in: .whitespaces).lowercased() } ?? "" }
        let s = setOf(first)
        return cands.allSatisfy { setOf($0) == s }
    }
}

private func usd(_ v: Double) -> String { String(format: "$%.2f", v) }

private func usdRange(_ r: PriceRange) -> String {
    if abs(r.max - r.min) < 0.005 { return usd(r.min) }
    return "\(usd(r.min))\u{2013}\(usd(r.max))"
}
