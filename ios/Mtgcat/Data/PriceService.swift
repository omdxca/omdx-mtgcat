// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Price lookup: local snapshot first, then the 24 h disk cache, then the Scryfall API.
actor PriceService {
    static let cacheTTL: TimeInterval = 24 * 3600
    static let minGap: TimeInterval = 0.1
    private var lastRequest: Date?
    private let cacheDir: URL
    private let store: CatalogStore

    init(store: CatalogStore) {
        self.store = store
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first!
        self.cacheDir = base.appendingPathComponent("mtgcat/prices", isDirectory: true)
        try? FileManager.default.createDirectory(at: cacheDir, withIntermediateDirectories: true)
    }

    func lookup(_ lookup: PriceLookup) async -> Result<PriceReport, Error> {
        do {
            if let snap = store.snapshotPrints() {
                let hit: [PrintPrice]?
                switch lookup {
                case .print(let id):
                    hit = snap.byId[id].map { [$0] }
                case .name(let name), .set(let name, _, _):
                    hit = snap.byName[name.lowercased()]
                }
                if let prints = hit, !prints.isEmpty {
                    let narrowed = PriceMath.narrow(lookup, prints: prints)
                    let scope: PriceScope = {
                        if case .name = lookup { return .allPrints }
                        return .print
                    }()
                    return .success(PriceReport(scope: scope, prints: narrowed, origin: .snapshot(date: snap.date)))
                }
            }
            if let cached = readCache(lookup) {
                let narrowed = PriceMath.narrow(lookup, prints: cached)
                let scope: PriceScope = {
                    if case .name = lookup { return .allPrints }
                    return .print
                }()
                return .success(PriceReport(scope: scope, prints: narrowed, origin: .cache))
            }
            let prints = try await lookupAPI(lookup)
            writeCache(lookup, prints: prints)
            let narrowed = PriceMath.narrow(lookup, prints: prints)
            let scope: PriceScope = {
                if case .name = lookup { return .allPrints }
                return .print
            }()
            return .success(PriceReport(scope: scope, prints: narrowed, origin: .api))
        } catch {
            return .failure(error)
        }
    }

    private func lookupAPI(_ lookup: PriceLookup) async throws -> [PrintPrice] {
        switch lookup {
        case .print(let id):
            let url = URL(string: "https://api.scryfall.com/cards/\(Link.pct(id))")!
            let obj = try await get(url)
            guard let p = PriceMath.parseCard(obj) else { throw CatalogStoreError.parse("card without id") }
            return [p]
        case .name(let name), .set(let name, _, _):
            var url = URL(string: "https://api.scryfall.com/cards/search?q=\(Link.pct(PriceMath.exactNameQuery(name)))&unique=prints&order=released")!
            var all: [PrintPrice] = []
            for _ in 0..<12 {
                do {
                    let obj = try await get(url)
                    let (page, next) = PriceMath.parseList(obj)
                    all.append(contentsOf: page)
                    if let n = next, n.hasPrefix("https://api.scryfall.com/"), let u = URL(string: n) {
                        url = u
                    } else {
                        break
                    }
                } catch let e as CatalogStoreError {
                    if case .network(let s) = e, s.contains("404") { break }
                    throw e
                }
            }
            return all
        }
    }

    private func get(_ url: URL) async throws -> [String: Any] {
        await pace()
        var req = URLRequest(url: url)
        req.setValue(CatalogStore.userAgent, forHTTPHeaderField: "User-Agent")
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        req.timeoutInterval = 10
        let (data, resp) = try await URLSession.shared.data(for: req)
        if let http = resp as? HTTPURLResponse {
            if http.statusCode == 404 { throw CatalogStoreError.network("Scryfall answered HTTP 404") }
            if !(200...299).contains(http.statusCode) {
                throw CatalogStoreError.network("Scryfall answered HTTP \(http.statusCode)")
            }
        }
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw CatalogStoreError.parse("unreadable Scryfall answer")
        }
        return obj
    }

    private func pace() async {
        if let last = lastRequest {
            let wait = Self.minGap - Date().timeIntervalSince(last)
            if wait > 0 { try? await Task.sleep(nanoseconds: UInt64(wait * 1_000_000_000)) }
        }
        lastRequest = Date()
    }

    private func cacheName(_ lookup: PriceLookup) -> String {
        switch lookup {
        case .print(let id):
            let safe = id.filter { $0.isLetter || $0.isNumber || $0 == "-" }
            return "card-\(safe).json"
        case .name(let n), .set(let n, _, _):
            var s = Link.slug(n)
            if s.count > 40 { s = String(s.prefix(40)) }
            while s.hasSuffix("-") { s.removeLast() }
            return "name-\(s)-\(fnv(n)).json"
        }
    }

    private func readCache(_ lookup: PriceLookup) -> [PrintPrice]? {
        let url = cacheDir.appendingPathComponent(cacheName(lookup))
        guard let data = try? Data(contentsOf: url),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let fetched = obj["fetched_at"] as? Double ?? (obj["fetched_at"] as? Int).map(Double.init),
              Date().timeIntervalSince1970 - fetched < Self.cacheTTL,
              let arr = obj["prints"] as? [[String: Any]] else { return nil }
        return arr.compactMap { row in
            guard let id = row["id"] as? String else { return nil }
            return PrintPrice(
                id: id,
                set: row["set"] as? String ?? "",
                collectorNumber: row["collector_number"] as? String ?? "",
                usd: PriceMath.money(row["usd"]),
                usdFoil: PriceMath.money(row["usd_foil"]),
                usdEtched: PriceMath.money(row["usd_etched"]),
                eur: PriceMath.money(row["eur"]),
                eurFoil: PriceMath.money(row["eur_foil"]),
                tix: PriceMath.money(row["tix"])
            )
        }
    }

    private func writeCache(_ lookup: PriceLookup, prints: [PrintPrice]) {
        let rows: [[String: Any]] = prints.map { p in
            var m: [String: Any] = ["id": p.id, "set": p.set, "collector_number": p.collectorNumber]
            if let v = p.usd { m["usd"] = v }
            if let v = p.usdFoil { m["usd_foil"] = v }
            if let v = p.usdEtched { m["usd_etched"] = v }
            if let v = p.eur { m["eur"] = v }
            if let v = p.eurFoil { m["eur_foil"] = v }
            if let v = p.tix { m["tix"] = v }
            return m
        }
        let obj: [String: Any] = ["fetched_at": Date().timeIntervalSince1970, "prints": rows]
        if let data = try? JSONSerialization.data(withJSONObject: obj) {
            try? data.write(to: cacheDir.appendingPathComponent(cacheName(lookup)), options: .atomic)
        }
    }
}

private func fnv(_ s: String) -> String {
    var h: UInt64 = 0xcbf29ce484222325
    for b in s.utf8 {
        h ^= UInt64(b)
        h = h &* 0x100000001b3
    }
    return String(format: "%016llx", h)
}
