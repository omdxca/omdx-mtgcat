// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// What the collector line says, as far as it could be read.
/// Port of `src/art/settle.rs` collector-line parsing.
struct CollectorRead: Equatable {
    var number: UInt32?
    var total: UInt32?
    var rarity: Character?
    var set: String?
    var tokens: [String] = []

    var isEmpty: Bool { number == nil && set == nil }
}

enum Collector {
    private static let langs: Set<String> = [
        "EN", "DE", "FR", "IT", "ES", "SP", "PT", "JA", "JP", "KO", "RU", "ZHS", "ZHT", "CS", "CT", "PH", "LA",
    ]
    private static let rarities: Set<Character> = ["C", "U", "R", "M", "L", "S", "T"]

    static func parse(_ text: String) -> CollectorRead {
        var r = CollectorRead()
        let norm = String(text.uppercased().map { c -> Character in
            switch c {
            case "•", "·", "*", "+", "★", "|", ",": return " "
            default: return c
            }
        })
        let lines: [[String]] = norm.split(separator: "\n", omittingEmptySubsequences: false).map { line in
            line.split(whereSeparator: { $0.isWhitespace }).map { tok in
                String(tok).trimmingCharacters(in: CharacterSet(charactersIn: ".:;"))
            }.filter { !$0.isEmpty }
        }
        outer: for toks in lines {
            let joined = toks.joined(separator: " ")
                .replacingOccurrences(of: " / ", with: "/")
                .replacingOccurrences(of: "/ ", with: "/")
                .replacingOccurrences(of: " /", with: "/")
            for t in joined.split(separator: " ") {
                if let slash = t.firstIndex(of: "/") {
                    let a = String(t[..<slash])
                    var b = String(t[t.index(after: slash)...])
                    let tail: Character? = {
                        guard b.count > 1, let last = b.last, rarities.contains(last) else { return nil }
                        return last
                    }()
                    while let last = b.last, !last.isNumber { b.removeLast() }
                    if digitsOnly(a), digitsOnly(b), a.count <= 4, b.count <= 4,
                       let n = UInt32(a), let tot = UInt32(b), n > 0, tot > 0, n <= tot * 2 {
                        r.number = n
                        r.total = tot
                        r.rarity = tail
                        break outer
                    }
                }
            }
        }
        for toks in lines {
            for (i, t) in toks.enumerated() {
                let code: String
                var lang: Bool
                if let dash = t.firstIndex(of: "-") {
                    let c = String(t[..<dash])
                    let l = String(t[t.index(after: dash)...])
                    if langs.contains(l) || (l.count > 4 && l.hasPrefix("EN")) {
                        code = c
                        lang = true
                    } else {
                        code = t
                        lang = i + 1 < toks.count && langs.contains(toks[i + 1])
                    }
                } else {
                    code = t
                    lang = i + 1 < toks.count && langs.contains(toks[i + 1])
                }
                if i + 1 < toks.count, toks[i + 1].count > 4, toks[i + 1].hasPrefix("EN") { lang = true }
                if lang, r.set == nil, (2...5).contains(code.count),
                   code.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }),
                   code.contains(where: \.isLetter) {
                    r.set = code.lowercased()
                }
            }
            if r.number == nil {
                for t in toks {
                    guard let first = t.first else { continue }
                    let rest = String(t.dropFirst())
                    if rarities.contains(first), digitsOnly(rest), rest.count == 4, let n = UInt32(rest), n > 0, toks.count <= 2 {
                        r.number = n
                        r.rarity = first
                    }
                }
            }
            if r.number == nil {
                let nums = toks.filter { digitsOnly($0) && ($0.count == 3 || ($0.count == 4 && $0.hasPrefix("0"))) }
                let restOK = toks.allSatisfy { digitsOnly($0) || ($0.count == 1 && $0.allSatisfy(\.isLetter)) }
                if nums.count == 1, restOK, let n = UInt32(nums[0]), n > 0 {
                    r.number = n
                }
            }
            if r.number != nil, r.rarity == nil {
                if let t = toks.first(where: { $0.count == 1 && rarities.contains($0.first!) }) {
                    r.rarity = t.first
                }
            }
        }
        r.tokens = lines.flatMap { $0 }
        return r
    }

    static func printedIdentity(_ label: String) -> (set: String, number: UInt32?) {
        let parts = label.split(separator: "#", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
        let set = (parts.first ?? "").lowercased()
        let cn = parts.count > 1 ? parts[1] : ""
        func leadDigits(_ s: String) -> UInt32? {
            let d = String(s.drop(while: { !$0.isNumber }).prefix(while: { $0.isNumber }))
            return UInt32(d)
        }
        if set == "plst", let dash = cn.firstIndex(of: "-") {
            return (String(cn[..<dash]).lowercased(), leadDigits(String(cn[cn.index(after: dash)...])))
        }
        if set.count == 4, set.hasPrefix("p"), cn.first?.isNumber == true {
            return (String(set.dropFirst()), leadDigits(cn))
        }
        return (set, leadDigits(cn))
    }

    static func sameCode(_ read: String, _ printed: String) -> Bool {
        let a = Array(read.uppercased()), b = Array(printed.uppercased())
        guard a.count == b.count else { return false }
        return zip(a, b).allSatisfy { fold($0) == fold($1) }
    }

    static func collectorAllows(_ read: CollectorRead, labels: [String]) -> [Bool]? {
        let runIn: [String]
        if read.set == nil {
            runIn = labels.map { printedIdentity($0).set }.filter { code in
                read.tokens.contains { t in
                    t.count > code.count + 2 && sameCode(String(t.prefix(code.count)), code) && t.dropFirst(code.count).hasPrefix("EN")
                }
            }
        } else {
            runIn = []
        }
        if read.isEmpty && runIn.isEmpty { return nil }
        if let set = read.set, read.total != nil, !labels.contains(where: { sameCode(set, printedIdentity($0).set) }) {
            var numberOnly = read
            numberOnly.set = nil
            numberOnly.tokens = []
            return collectorAllows(numberOnly, labels: labels)
        }
        let lone = read.total == nil && read.set == nil && runIn.isEmpty
        let number: UInt32? = {
            guard let n = read.number else { return nil }
            if lone && labels.compactMap({ printedIdentity($0).number }).contains(where: { oneDigitApart(n, $0) }) {
                return nil
            }
            return n
        }()
        if number == nil && read.set == nil && runIn.isEmpty { return nil }
        return labels.map { l in
            let (code, num) = printedIdentity(l)
            let numOK = number.map { num == $0 } ?? true
            let setOK: Bool
            if let s = read.set {
                setOK = sameCode(s, code)
            } else {
                setOK = runIn.isEmpty || runIn.contains(code)
            }
            return numOK && setOK
        }
    }

    private static func digitsOnly(_ s: String) -> Bool {
        !s.isEmpty && s.allSatisfy(\.isNumber)
    }

    private static func fold(_ c: Character) -> Character {
        switch c {
        case "O", "Q", "D", "0": return "0"
        case "I", "L", "1": return "1"
        case "S", "5": return "5"
        case "B", "8": return "8"
        case "Z", "2": return "2"
        case "G", "6": return "6"
        default: return c
        }
    }

    private static func oneDigitApart(_ a: UInt32, _ b: UInt32) -> Bool {
        let sa = String(format: "%03d", a), sb = String(format: "%03d", b)
        guard sa.count == sb.count else { return false }
        return zip(sa, sb).filter { $0 != $1 }.count == 1
    }
}
