// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

struct CatalogMeta: Codable, Equatable {
    var schema: Int
    var source: String
    var sourceUpdatedAt: String
    var fetchedAt: UInt64
    var count: Int
    var printingCount: Int
    var snapshotDate: String
    var links: Bool
}

enum CatalogStoreError: LocalizedError {
    case noCatalog
    case tooFewCards(Int)
    case network(String)
    case parse(String)

    var errorDescription: String? {
        switch self {
        case .noCatalog: return "No card catalog on this phone. Download it from Scryfall first."
        case .tooFewCards(let n): return "Only \(n) cards parsed; refusing to replace the catalog."
        case .network(let s): return s
        case .parse(let s): return s
        }
    }
}

/// On-device catalog derived from Scryfall bulk data, cached in Application Support.
final class CatalogStore {
    static let schema = 1
    static let userAgent = "mtgcat-ios/0.1.0 (personal card scanner; iPhone)"

    let root: URL
    private(set) var catalog: Catalog?
    private(set) var meta: CatalogMeta?

    init(root: URL? = nil) {
        if let root {
            self.root = root
        } else {
            let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
            self.root = base.appendingPathComponent("mtgcat", isDirectory: true)
        }
        try? FileManager.default.createDirectory(at: self.root, withIntermediateDirectories: true)
        self.meta = readMeta()
    }

    var namesURL: URL { root.appendingPathComponent("names-v1.jsonl") }
    var printingsURL: URL { root.appendingPathComponent("printings-v1.jsonl") }
    var metaURL: URL { root.appendingPathComponent("meta.json") }
    var pricesDir: URL { root.appendingPathComponent("prices", isDirectory: true) }

    var isReady: Bool { (catalog?.count ?? 0) > 0 || FileManager.default.fileExists(atPath: namesURL.path) }

    func load() throws -> Catalog {
        if let catalog, catalog.count > 0 { return catalog }
        guard FileManager.default.fileExists(atPath: namesURL.path) else { throw CatalogStoreError.noCatalog }
        let cards = try readJSONL(namesURL, as: CardEntry.self)
        let prints: [Printing]
        if FileManager.default.fileExists(atPath: printingsURL.path) {
            prints = try readJSONL(printingsURL, as: Printing.self)
        } else {
            prints = []
        }
        let c = Catalog(cards: cards, printings: prints)
        catalog = c
        meta = readMeta()
        return c
    }

    func statusLine() -> String {
        guard let m = meta ?? readMeta() else { return "No catalog downloaded yet." }
        let age = Date().timeIntervalSince1970 - Double(m.fetchedAt)
        let hours = Int(age / 3600)
        return "\(m.count) names, \(m.printingCount) printings, snapshot \(m.snapshotDate), fetched \(hours) h ago."
    }

    /// Download `default_cards` (every printing, with prices) and `oracle_cards` (canonical names).
    func update(force: Bool, progress: @escaping (String) -> Void) async throws {
        if !force, let m = meta ?? readMeta(), m.schema == Self.schema,
           UInt64(Date().timeIntervalSince1970) - m.fetchedAt < 24 * 3600 {
            progress("Catalog is less than 24 h old (\(m.count) names).")
            _ = try load()
            return
        }
        progress("Checking Scryfall bulk data…")
        let bulk = try await fetchJSON(URL(string: "https://api.scryfall.com/bulk-data")!)
        guard let data = bulk["data"] as? [[String: Any]] else {
            throw CatalogStoreError.parse("bulk-data list missing")
        }
        func item(_ type: String) throws -> (url: URL, updated: String) {
            guard let row = data.first(where: { ($0["type"] as? String) == type }),
                  let uri = row["jsonl_download_uri"] as? String,
                  let url = URL(string: uri) else {
                throw CatalogStoreError.parse("no \(type) jsonl_download_uri")
            }
            return (url, row["updated_at"] as? String ?? "")
        }
        let oracle = try item("oracle_cards")
        let defaults = try item("default_cards")

        progress("Downloading card names…")
        let oracleCards = try await downloadAndParseOracle(oracle.url, progress: progress)
        if oracleCards.count < 1000 { throw CatalogStoreError.tooFewCards(oracleCards.count) }

        progress("Downloading printings and prices…")
        let parsed = try await downloadAndParseDefault(defaults.url, progress: progress)
        if parsed.printings.count < 1000 { throw CatalogStoreError.tooFewCards(parsed.printings.count) }

        let day = Self.localDate()
        let meta = CatalogMeta(
            schema: Self.schema,
            source: defaults.url.absoluteString,
            sourceUpdatedAt: defaults.updated,
            fetchedAt: UInt64(Date().timeIntervalSince1970),
            count: oracleCards.count,
            printingCount: parsed.printings.count,
            snapshotDate: day,
            links: true
        )
        try writeJSONL(oracleCards, to: namesURL)
        try writeJSONL(parsed.printings, to: printingsURL)
        try writePrices(parsed.printings, date: day)
        let metaData = try JSONEncoder.pretty.encode(meta)
        try metaData.write(to: metaURL, options: .atomic)
        catalog = Catalog(cards: oracleCards, printings: parsed.printings)
        self.meta = meta
        progress("Saved \(oracleCards.count) names and \(parsed.printings.count) printings.")
    }

    func snapshotPrints() -> (date: String, byId: [String: PrintPrice], byName: [String: [PrintPrice]])? {
        guard let m = meta ?? readMeta() else { return nil }
        let url = pricesDir.appendingPathComponent(m.snapshotDate).appendingPathComponent("prices.jsonl")
        guard let prints = try? readJSONL(url, as: SnapshotRow.self) else { return nil }
        var byId: [String: PrintPrice] = [:]
        var byName: [String: [PrintPrice]] = [:]
        for r in prints {
            let p = r.printPrice
            byId[p.id] = p
            byName[r.name.lowercased(), default: []].append(p)
        }
        return (m.snapshotDate, byId, byName)
    }

    // MARK: - download / parse

    private func downloadAndParseOracle(_ url: URL, progress: @escaping (String) -> Void) async throws -> [CardEntry] {
        let jsonl = try await downloadGunzip(url, name: "oracle", progress: progress)
        defer { try? FileManager.default.removeItem(at: jsonl) }
        return try parseOracle(jsonl)
    }

    private func downloadAndParseDefault(_ url: URL, progress: @escaping (String) -> Void) async throws -> (printings: [Printing], names: [CardEntry]) {
        let jsonl = try await downloadGunzip(url, name: "default", progress: progress)
        defer { try? FileManager.default.removeItem(at: jsonl) }
        return try parseDefault(jsonl)
    }

    private func downloadGunzip(_ url: URL, name: String, progress: @escaping (String) -> Void) async throws -> URL {
        var req = URLRequest(url: url)
        req.setValue(Self.userAgent, forHTTPHeaderField: "User-Agent")
        req.setValue("application/json, application/gzip, */*", forHTTPHeaderField: "Accept")
        let (tmp, resp) = try await URLSession.shared.download(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw CatalogStoreError.network("Scryfall answered HTTP \(http.statusCode)")
        }
        progress("Unpacking \(name)…")
        let gz = root.appendingPathComponent("\(name).jsonl.gz")
        let out = root.appendingPathComponent("\(name).jsonl.tmp")
        try? FileManager.default.removeItem(at: gz)
        try FileManager.default.moveItem(at: tmp, to: gz)
        try? FileManager.default.removeItem(at: out)
        try Gzip.decompress(from: gz, to: out)
        try? FileManager.default.removeItem(at: gz)
        return out
    }

    static let skipLayouts: Set<String> = ["art_series", "emblem", "vanguard", "planar", "scheme", "double_faced_token"]
    static let tokenLayouts: Set<String> = ["token", "double_faced_token"]

    static func keep(lang: String, layout: String, includeTokens: Bool = false) -> Bool {
        if !lang.isEmpty && lang != "en" { return false }
        if tokenLayouts.contains(layout) { return includeTokens }
        return !skipLayouts.contains(layout)
    }

    func parseOracle(_ url: URL) throws -> [CardEntry] {
        var out: [CardEntry] = []
        var seen = Set<String>()
        try forEachJSONLine(url) { obj in
            let lang = obj["lang"] as? String ?? ""
            let layout = obj["layout"] as? String ?? ""
            guard Self.keep(lang: lang, layout: layout) else { return }
            guard let name = obj["name"] as? String else { return }
            if !seen.insert(name).inserted { return }
            let faces: [String]
            if let cf = obj["card_faces"] as? [[String: Any]], cf.count > 1 {
                faces = cf.compactMap { $0["name"] as? String }
            } else {
                faces = []
            }
            let uri = (obj["scryfall_uri"] as? String).map(Link.shorten)
            out.append(CardEntry(name: name, oracleId: obj["oracle_id"] as? String ?? "", faces: faces, uri: uri))
        }
        out.sort { $0.name < $1.name }
        return out
    }

    func parseDefault(_ url: URL) throws -> (printings: [Printing], names: [CardEntry]) {
        var prints: [Printing] = []
        var names: [String: CardEntry] = [:]
        try forEachJSONLine(url) { obj in
            let lang = obj["lang"] as? String ?? ""
            let layout = obj["layout"] as? String ?? ""
            guard Self.keep(lang: lang, layout: layout) else { return }
            guard let id = obj["id"] as? String, let name = obj["name"] as? String else { return }
            let prices = obj["prices"] as? [String: Any]
            func money(_ k: String) -> Double? { PriceMath.money(prices?[k]) }
            let p = Printing(
                id: id,
                oracleId: obj["oracle_id"] as? String ?? "",
                name: name,
                set: obj["set"] as? String ?? "",
                collectorNumber: obj["collector_number"] as? String ?? "",
                illustrationId: obj["illustration_id"] as? String ?? "",
                lang: lang,
                usd: money("usd"), usdFoil: money("usd_foil"), usdEtched: money("usd_etched"),
                eur: money("eur"), eurFoil: money("eur_foil"), tix: money("tix")
            )
            prints.append(p)
            if names[name] == nil {
                let faces: [String]
                if let cf = obj["card_faces"] as? [[String: Any]], cf.count > 1 {
                    faces = cf.compactMap { $0["name"] as? String }
                } else {
                    faces = []
                }
                names[name] = CardEntry(
                    name: name,
                    oracleId: p.oracleId,
                    faces: faces,
                    uri: (obj["scryfall_uri"] as? String).map(Link.shorten)
                )
            }
        }
        return (prints, names.values.sorted { $0.name < $1.name })
    }

    // MARK: - files

    private func readMeta() -> CatalogMeta? {
        guard let data = try? Data(contentsOf: metaURL) else { return nil }
        return try? JSONDecoder().decode(CatalogMeta.self, from: data)
    }

    private func writeJSONL<T: Encodable>(_ rows: [T], to url: URL) throws {
        let enc = JSONEncoder()
        var data = Data()
        for r in rows {
            data.append(try enc.encode(r))
            data.append(0x0A)
        }
        try data.write(to: url, options: .atomic)
    }

    private func writePrices(_ prints: [Printing], date: String) throws {
        let dir = pricesDir.appendingPathComponent(date, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let rows = prints.map {
            SnapshotRow(
                id: $0.id, oracleId: $0.oracleId, name: $0.name, set: $0.set,
                collectorNumber: $0.collectorNumber, usd: $0.usd, usdFoil: $0.usdFoil,
                usdEtched: $0.usdEtched, eur: $0.eur, eurFoil: $0.eurFoil, tix: $0.tix
            )
        }
        try writeJSONL(rows, to: dir.appendingPathComponent("prices.jsonl"))
    }

    private func readJSONL<T: Decodable>(_ url: URL, as: T.Type) throws -> [T] {
        let dec = JSONDecoder()
        var out: [T] = []
        try forEachLine(url) { line in
            if line.isEmpty { return }
            out.append(try dec.decode(T.self, from: Data(line.utf8)))
        }
        return out
    }

    private func fetchJSON(_ url: URL) async throws -> [String: Any] {
        var req = URLRequest(url: url)
        req.setValue(Self.userAgent, forHTTPHeaderField: "User-Agent")
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        let (data, resp) = try await URLSession.shared.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw CatalogStoreError.network("Scryfall answered HTTP \(http.statusCode)")
        }
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw CatalogStoreError.parse("unreadable JSON")
        }
        return obj
    }

    static func localDate() -> String {
        let f = DateFormatter()
        f.calendar = Calendar(identifier: .gregorian)
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f.string(from: Date())
    }
}

struct SnapshotRow: Codable {
    var id: String
    var oracleId: String?
    var name: String
    var set: String
    var collectorNumber: String
    var usd: Double?
    var usdFoil: Double?
    var usdEtched: Double?
    var eur: Double?
    var eurFoil: Double?
    var tix: Double?

    enum CodingKeys: String, CodingKey {
        case id, name, set, usd, eur, tix
        case oracleId = "oracle_id"
        case collectorNumber = "collector_number"
        case usdFoil = "usd_foil"
        case usdEtched = "usd_etched"
        case eurFoil = "eur_foil"
    }

    var printPrice: PrintPrice {
        PrintPrice(id: id, set: set, collectorNumber: collectorNumber, usd: usd, usdFoil: usdFoil, usdEtched: usdEtched, eur: eur, eurFoil: eurFoil, tix: tix)
    }
}

func forEachLine(_ url: URL, _ body: (String) throws -> Void) throws {
    let handle = try FileHandle(forReadingFrom: url)
    defer { try? handle.close() }
    var buf = Data()
    while true {
        let chunk = try handle.read(upToCount: 64 * 1024) ?? Data()
        if chunk.isEmpty { break }
        buf.append(chunk)
        while let range = buf.firstRange(of: Data([0x0A])) {
            let lineData = buf.subdata(in: buf.startIndex..<range.lowerBound)
            buf.removeSubrange(buf.startIndex..<range.upperBound)
            if let line = String(data: lineData, encoding: .utf8) {
                try body(line.trimmingCharacters(in: CharacterSet(charactersIn: "\r")))
            }
        }
    }
    if !buf.isEmpty, let line = String(data: buf, encoding: .utf8) {
        try body(line)
    }
}

func forEachJSONLine(_ url: URL, _ body: ([String: Any]) throws -> Void) throws {
    try forEachLine(url) { line in
        let t = line.trimmingCharacters(in: .whitespaces)
        if t.isEmpty || t == "[" || t == "]" { return }
        let trimmed = t.hasSuffix(",") ? String(t.dropLast()) : t
        guard let obj = try JSONSerialization.jsonObject(with: Data(trimmed.utf8)) as? [String: Any] else { return }
        try body(obj)
    }
}

extension JSONEncoder {
    static var pretty: JSONEncoder {
        let e = JSONEncoder()
        e.outputFormatting = [.prettyPrinted, .sortedKeys]
        return e
    }
}
