// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Fuzzy matching of a noisy OCR string to a canonical card name.
/// Port of `src/catalog/matcher.rs`.
struct MatchCandidate: Equatable {
    var id: CardIdentity
    var score: Float
}

struct MatchResult: Equatable {
    var query: String
    var best: MatchCandidate?
    var runnerUp: Float
    var runnerUpName: String?

    var score: Float { best?.score ?? 0 }
    var margin: Float { score - runnerUp }
}

enum Matcher {
    private static let ocrPairs: [(Character, Character)] = [
        ("c", "e"), ("c", "t"), ("e", "g"), ("e", "q"), ("i", "l"), ("f", "t"), ("u", "v"),
    ]
    private static let ocrRescore = 500

    static func bestMatches(_ catalog: Catalog, raw: String) -> MatchResult {
        matchImpl(catalog, raw: raw, prefixRule: true)
    }

    static func bestMatchesStrict(_ catalog: Catalog, raw: String) -> MatchResult {
        matchImpl(catalog, raw: raw, prefixRule: false)
    }

    static func damerauLevenshtein(_ a: String, _ b: String) -> Int {
        let ac = Array(a), bc = Array(b)
        let n = ac.count, m = bc.count
        if n == 0 { return m }
        if m == 0 { return n }
        var prev2 = Array(0...m)
        var prev = Array(0...m)
        var cur = Array(repeating: 0, count: m + 1)
        for i in 1...n {
            cur[0] = i
            for j in 1...m {
                let cost = ac[i - 1] == bc[j - 1] ? 0 : 1
                var v = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + cost)
                if i > 1 && j > 1 && ac[i - 1] == bc[j - 2] && ac[i - 2] == bc[j - 1] {
                    v = min(v, prev2[j - 2] + 1)
                }
                cur[j] = v
            }
            swap(&prev2, &prev)
            swap(&prev, &cur)
        }
        return prev[m]
    }

    static func similarity(_ a: String, _ b: String) -> Float {
        let la = a.count, lb = b.count
        let m = max(la, lb)
        if m == 0 { return 0 }
        return 1 - Float(damerauLevenshtein(a, b)) / Float(m)
    }

    static func ocrDistance(_ a: String, _ b: String) -> Float {
        let ac = Array(a), bc = Array(b)
        let n = ac.count, m = bc.count
        let w = m + 1
        var rows = Array(repeating: Float(0), count: 3 * w)
        for j in 0...m { rows[j] = Float(j) }
        if n == 0 { return Float(m) }
        for i in 1...n {
            let cur = (i % 3) * w
            let prev = ((i - 1) % 3) * w
            let prev2 = ((i + 1) % 3) * w
            rows[cur] = Float(i)
            for j in 1...m {
                var v = min(rows[prev + j] + 1, rows[cur + j - 1] + 1, rows[prev + j - 1] + subCost(ac[i - 1], bc[j - 1]))
                if i > 1 && j > 1 && ac[i - 1] == bc[j - 2] && ac[i - 2] == bc[j - 1] {
                    v = min(v, rows[prev2 + j - 2] + 1)
                }
                rows[cur + j] = v
            }
        }
        return rows[(n % 3) * w + m]
    }

    static func ocrSimilarity(_ a: String, _ b: String) -> Float {
        let m = max(a.count, b.count)
        if m == 0 { return 0 }
        return 1 - ocrDistance(a, b) / Float(m)
    }

    private static func subCost(_ x: Character, _ y: Character) -> Float {
        if x == y { return 0 }
        if ocrPairs.contains(where: { ($0.0 == x && $0.1 == y) || ($0.0 == y && $0.1 == x) }) { return 0.5 }
        return 1
    }

    static func score(query: String, key: String, prefixRule: Bool, ocr: Bool) -> Float {
        let sim: (String, String) -> Float = ocr ? ocrSimilarity : similarity
        var full = sim(query, key)
        let qSpaces = query.filter { $0 == " " }.count
        let kSpaces = key.filter { $0 == " " }.count
        if qSpaces != kSpaces {
            let q = query.replacingOccurrences(of: " ", with: "")
            let k = key.replacingOccurrences(of: " ", with: "")
            full = max(full, sim(q, k) - 0.01)
        }
        let kl = key.count
        if !prefixRule || query.count <= kl + 1 || kl < 4 {
            return full
        }
        var best = full
        let words = query.indices.filter { query[$0] == " " }.map { query.distance(from: query.startIndex, to: $0) }
        let total = words.count + 1
        for (k, end) in words.enumerated() {
            let dropped = total - (k + 1)
            let prefix = String(query.prefix(end))
            if Float(prefix.count) < Float(kl) * 0.7 || Float(prefix.count) > Float(kl) * 1.3 { continue }
            var sp = sim(prefix, key)
            let pSpaces = prefix.filter { $0 == " " }.count
            if pSpaces != kSpaces {
                sp = max(sp, sim(prefix.replacingOccurrences(of: " ", with: ""), key.replacingOccurrences(of: " ", with: "")) - 0.01)
            }
            let p = sp - 0.08 * Float(dropped) - 0.02
            best = max(best, p)
        }
        return best
    }

    private static func matchImpl(_ catalog: Catalog, raw: String, prefixRule: Bool) -> MatchResult {
        let query = Normalize.cleanOCR(raw)
        var res = MatchResult(query: query, best: nil, runnerUp: 0, runnerUpName: nil)
        if query.count < 2 { return res }
        let ql = Float(query.count)
        var scored: [(Float, Int)] = []
        scored.reserveCapacity(catalog.aliases.count)
        for (i, a) in catalog.aliases.enumerated() {
            let kl = Float(a.key.count)
            if kl > ql && ql / kl < 0.55 { continue }
            if kl < ql * 0.4 { continue }
            scored.append((score(query: query, key: a.key, prefixRule: prefixRule, ocr: false), i))
        }
        if prefixRule && !scored.isEmpty {
            let k = min(ocrRescore, scored.count)
            scored.sort { $0.0 > $1.0 }
            for i in 0..<k {
                let idx = scored[i].1
                scored[i].0 = max(scored[i].0, score(query: query, key: catalog.aliases[idx].key, prefixRule: true, ocr: true))
            }
        }
        var best: (Float, Int)?
        var second: (Float, Int)?
        for (s, i) in scored {
            let a = catalog.aliases[i]
            if let (bs, bi) = best, s <= bs {
                if catalog.aliases[bi].card != a.card && (second == nil || s > second!.0) {
                    second = (s, i)
                }
            } else {
                if let (bs, bi) = best, catalog.aliases[bi].card != a.card {
                    second = (bs, bi)
                }
                best = (s, i)
            }
        }
        if let (s, i) = best {
            res.best = MatchCandidate(id: catalog.identity(catalog.aliases[i]), score: s)
        }
        if let (s, i) = second {
            res.runnerUp = s
            res.runnerUpName = catalog.cards[catalog.aliases[i].card].name
        }
        return res
    }
}

/// Confidence rule from `src/pipeline.rs`.
struct ConfidenceRule {
    var minScore: Float = 0.85
    var minMargin: Float = 0.06
    var minOCRConf: Float = 25
    var looseScore: Float = 0.72
    var looseMargin: Float = 0.15
    static let looseMinOCRConf: Float = 5

    func isConfident(ocrConf: Float, match: MatchResult) -> Bool {
        let exact = match.score >= 0.999 && match.margin > 0
        let strict = ocrConf >= minOCRConf && match.score >= minScore && (match.margin >= minMargin || exact)
        let letters = match.query.filter(\.isLetter).count
        let loose = looseScore > 0 && match.score >= looseScore && match.margin >= looseMargin
            && letters >= 8 && ocrConf >= Self.looseMinOCRConf
        return match.best != nil && (strict || loose)
    }

    func isStrong(match: MatchResult) -> Bool {
        match.score >= 0.999 && match.margin >= 0.06
    }
}
