// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// One card on the scanned list, with the fields mtgcat writes to YAML.
struct ScannedCard: Identifiable, Codable, Equatable {
    var id: UUID
    var event: String
    var name: String
    var oracleId: String
    var face: String?
    var score: Double
    var ocrConf: Double
    var votes: Int
    var reader: String
    var method: String
    var set: String?
    var collectorNumber: String?
    var setExact: Bool?
    var setConfidence: String?
    var setCandidates: [String]
    var setResolvedBy: String?
    var scryfallURI: String?
    var scryfall: String?
    var scryfallURL: String?
    var orient: String
    var session: Int
    var printingId: String?
    var previous: String?
    var priceText: String?
    var priceShort: String?
    var priceUSD: Double?
    var priceFields: [String: PriceJSON]?
    var ts: Double

    init(
        id: UUID = UUID(),
        event: String = "card",
        name: String,
        oracleId: String,
        face: String? = nil,
        score: Double,
        ocrConf: Double,
        votes: Int,
        reader: String = "vision",
        method: String = "text",
        set: String? = nil,
        collectorNumber: String? = nil,
        setExact: Bool? = nil,
        setConfidence: String? = nil,
        setCandidates: [String] = [],
        setResolvedBy: String? = nil,
        scryfallURI: String? = nil,
        scryfall: String? = nil,
        scryfallURL: String? = nil,
        orient: String = "upright",
        session: Int,
        printingId: String? = nil,
        previous: String? = nil,
        priceText: String? = nil,
        priceShort: String? = nil,
        priceUSD: Double? = nil,
        priceFields: [String: PriceJSON]? = nil,
        ts: Double = Date().timeIntervalSince1970
    ) {
        self.id = id
        self.event = event
        self.name = name
        self.oracleId = oracleId
        self.face = face
        self.score = score
        self.ocrConf = ocrConf
        self.votes = votes
        self.reader = reader
        self.method = method
        self.set = set
        self.collectorNumber = collectorNumber
        self.setExact = setExact
        self.setConfidence = setConfidence
        self.setCandidates = setCandidates
        self.setResolvedBy = setResolvedBy
        self.scryfallURI = scryfallURI
        self.scryfall = scryfall
        self.scryfallURL = scryfallURL
        self.orient = orient
        self.session = session
        self.printingId = printingId
        self.previous = previous
        self.priceText = priceText
        self.priceShort = priceShort
        self.priceUSD = priceUSD
        self.priceFields = priceFields
        self.ts = ts
    }

    var uniqueKey: UniqueKey {
        Unique.key(name: name, set: set, collectorNumber: collectorNumber, confidence: setConfidence)
    }

    /// YAML record in the same key order as mtgcat `--format yaml`.
    func yamlValue() -> YamlValue {
        var pairs: [(String, YamlValue)] = [
            ("event", .string(event)),
            ("name", .string(name)),
            ("oracle_id", .string(oracleId)),
        ]
        if let face { pairs.append(("face", .string(face))) }
        if let previous { pairs.append(("previous", .string(previous))) }
        pairs.append(("score", .double(score)))
        pairs.append(("ocr_conf", .double(ocrConf)))
        pairs.append(("votes", .int(votes)))
        pairs.append(("reader", .string(reader)))
        pairs.append(("method", .string(method)))
        if let set, let collectorNumber, let setConfidence {
            pairs.append(("set", .string(set)))
            pairs.append(("collector_number", .string(collectorNumber)))
            pairs.append(("set_exact", .bool(setExact ?? (setConfidence == "exact"))))
            pairs.append(("set_confidence", .string(setConfidence)))
            if !setCandidates.isEmpty {
                pairs.append(("set_candidates", .array(setCandidates.map { .string($0) })))
            }
            if let setResolvedBy { pairs.append(("set_resolved_by", .string(setResolvedBy))) }
            pairs.append(("scryfall", .string(scryfall ?? Link.searchQuery(name: name, set: set, collectorNumber: collectorNumber))))
            pairs.append(("scryfall_url", .string(scryfallURL ?? Link.cardURL(set: set, collectorNumber: collectorNumber))))
        }
        if let scryfallURI { pairs.append(("scryfall_uri", .string(scryfallURI))) }
        pairs.append(("orient", .string(orient)))
        pairs.append(("session", .int(session)))
        if let priceFields {
            pairs.append(("price", priceJSONToYAML(priceFields)))
        }
        pairs.append(("ts", .double(ts)))
        return .ordered(pairs)
    }
}

/// JSON-compatible price object stored with a scanned card.
indirect enum PriceJSON: Codable, Equatable {
    case string(String)
    case int(Int)
    case double(Double)
    case bool(Bool)
    case array([PriceJSON])
    case object([String: PriceJSON])
    case null

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null; return }
        if let v = try? c.decode(Bool.self) { self = .bool(v); return }
        if let v = try? c.decode(Int.self) { self = .int(v); return }
        if let v = try? c.decode(Double.self) { self = .double(v); return }
        if let v = try? c.decode(String.self) { self = .string(v); return }
        if let v = try? c.decode([PriceJSON].self) { self = .array(v); return }
        if let v = try? c.decode([String: PriceJSON].self) { self = .object(v); return }
        throw DecodingError.dataCorruptedError(in: c, debugDescription: "unsupported price JSON")
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let v): try c.encode(v)
        case .int(let v): try c.encode(v)
        case .double(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .object(let v): try c.encode(v)
        }
    }

    static func from(_ v: YamlValue) -> PriceJSON {
        switch v {
        case .string(let s): return .string(s)
        case .int(let n): return .int(n)
        case .double(let n): return .double(n)
        case .bool(let b): return .bool(b)
        case .null: return .null
        case .array(let a): return .array(a.map(from))
        case .object(let o): return .object(o.mapValues(from))
        case .ordered(let p): return .object(Dictionary(uniqueKeysWithValues: p.map { ($0.0, from($0.1)) }))
        }
    }
}

func priceJSONToYAML(_ m: [String: PriceJSON]) -> YamlValue {
    // Keep mtgcat's price key order.
    let order = [
        "scope", "set", "collector_number", "usd", "usd_foil", "usd_etched", "eur", "eur_foil", "tix",
        "print_count", "priced_count",
        "usd_min", "usd_max", "usd_foil_min", "usd_foil_max", "usd_etched_min", "usd_etched_max",
        "eur_min", "eur_max", "eur_foil_min", "eur_foil_max", "tix_min", "tix_max",
        "prices", "price_source", "snapshot_date",
    ]
    var pairs: [(String, YamlValue)] = []
    var seen = Set<String>()
    for k in order {
        if let v = m[k] {
            pairs.append((k, yamlFromPrice(v)))
            seen.insert(k)
        }
    }
    for (k, v) in m where !seen.contains(k) {
        pairs.append((k, yamlFromPrice(v)))
    }
    return .ordered(pairs)
}

func yamlFromPrice(_ v: PriceJSON) -> YamlValue {
    switch v {
    case .string(let s): return .string(s)
    case .int(let n): return .int(n)
    case .double(let n): return .double(n)
    case .bool(let b): return .bool(b)
    case .null: return .null
    case .array(let a):
        return .array(a.map { item in
            if case .object(let o) = item {
                let order = ["set", "collector_number", "id", "usd", "usd_foil", "usd_etched", "eur", "eur_foil", "tix"]
                var pairs: [(String, YamlValue)] = []
                var seen = Set<String>()
                for k in order {
                    if let v = o[k] { pairs.append((k, yamlFromPrice(v))); seen.insert(k) }
                }
                for (k, v) in o where !seen.contains(k) { pairs.append((k, yamlFromPrice(v))) }
                return .ordered(pairs)
            }
            return yamlFromPrice(item)
        })
    case .object(let o):
        return .object(o.mapValues(yamlFromPrice))
    }
}

enum YAMLExport {
    static func document(_ cards: [ScannedCard]) -> String {
        Yaml.document(cards.map { $0.yamlValue() })
    }
}
