// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Scryfall page links. Port of `src/link.rs`.
enum Link {
    static let site = "https://scryfall.com/"

    static func stripUTM(_ url: String) -> String {
        let noFrag = url.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? url
        guard let q = noFrag.firstIndex(of: "?") else { return noFrag }
        let base = String(noFrag[..<q])
        let query = String(noFrag[noFrag.index(after: q)...])
        let keep = query.split(separator: "&").map(String.init).filter { p in
            !p.isEmpty && !p.lowercased().hasPrefix("utm_")
        }
        return keep.isEmpty ? base : "\(base)?\(keep.joined(separator: "&"))"
    }

    static func shorten(_ uri: String) -> String {
        let u = stripUTM(uri)
        if u.hasPrefix(site) { return String(u.dropFirst(site.count)) }
        return u
    }

    static func expand(_ stored: String) -> String {
        if stored.hasPrefix("http://") || stored.hasPrefix("https://") { return stored }
        return site + stored
    }

    static func pct(_ s: String) -> String {
        var o = ""
        for b in s.utf8 {
            if (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A)
                || b == 0x2D || b == 0x5F || b == 0x2E || b == 0x7E {
                o.append(Character(UnicodeScalar(b)))
            } else {
                o.append(String(format: "%%%02X", b))
            }
        }
        return o
    }

    static func slug(_ name: String) -> String {
        var o = ""
        for ch in foldUnicode(name) {
            if ch.isASCII && (ch.isLetter || ch.isNumber) {
                o.append(contentsOf: ch.lowercased())
            } else if ch == "'" || ch == "\u{2019}" {
                // Urza's -> urzas
            } else if !o.hasSuffix("-") {
                o.append("-")
            }
        }
        return o.trimmingCharacters(in: CharacterSet(charactersIn: "-"))
    }

    static func printURL(set: String, collectorNumber: String, name: String) -> String {
        let s = slug(name)
        let base = "\(site)card/\(pct(set.lowercased()))/\(pct(collectorNumber))"
        return s.isEmpty ? base : "\(base)/\(s)"
    }

    static func searchURL(_ name: String) -> String {
        "\(site)search?q=\(pct("!\"\(name.replacingOccurrences(of: "\"", with: "\\\""))\""))"
    }

    static func quoted(_ s: String) -> String {
        var o = "\""
        for c in s {
            if c == "\"" || c == "\\" { o.append("\\") }
            o.append(c)
        }
        o.append("\"")
        return o
    }

    static func cnTerm(_ collectorNumber: String) -> String {
        "cn:\(quoted(collectorNumber))"
    }

    static func setTerms(set: String, collectorNumber: String, guess: Bool) -> String {
        "s:\(set.lowercased()) \(cnTerm(collectorNumber))\(guess ? "?" : "")"
    }

    static func searchQuery(name: String, set: String, collectorNumber: String) -> String {
        "!\(quoted(name)) \(setTerms(set: set, collectorNumber: collectorNumber, guess: false))"
    }

    static func cardURL(set: String, collectorNumber: String) -> String {
        "\(site)card/\(pct(set.lowercased()))/\(pct(collectorNumber))"
    }

    private static func foldUnicode(_ s: String) -> String { Normalize.foldUnicode(s) }
}
