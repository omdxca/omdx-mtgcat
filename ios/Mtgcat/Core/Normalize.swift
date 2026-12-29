// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Text normalization shared by the catalog index and OCR output.
/// Port of `src/catalog/normalize.rs`.
enum Normalize {
    /// Lowercase, fold accents (`Lórien` -> `lorien`, `Æther` -> `aether`), turn every
    /// non-alphanumeric run into one space, trim. Apostrophes join words (`Urza's` -> `urzas`).
    static func normalize(_ s: String) -> String {
        let folded = foldUnicode(s).lowercased()
        var out = ""
        out.reserveCapacity(folded.count)
        var space = false
        for c in folded {
            if c.isASCII && (c.isLetter || c.isNumber) {
                if space && !out.isEmpty { out.append(" ") }
                space = false
                out.append(c)
            } else if c == "'" {
                // apostrophes join words
            } else {
                space = true
            }
        }
        return out
    }

    /// Fold characters OCR commonly confuses so they compare equal.
    static func foldConfusables(_ s: String) -> String {
        var out = ""
        out.reserveCapacity(s.count)
        for c in s {
            switch c {
            case "1", "|": out.append("l")
            case "0": out.append("o")
            case "5": out.append("s")
            case "8": out.append("b")
            default: out.append(c)
            }
        }
        return out.replacingOccurrences(of: "rn", with: "m")
    }

    /// Clean an OCR line before matching: drop short junk tokens at the ends that
    /// usually come from the frame edge or mana symbols (`| Lightning Bolt @ R`).
    static func cleanOCR(_ s: String) -> String {
        let n = normalize(s)
        var toks = n.split(separator: " ").map(String.init).filter { !$0.isEmpty }
        func junk(_ t: String) -> Bool {
            t.count <= 1 || t.allSatisfy(\.isNumber)
        }
        while toks.count > 1, junk(toks[toks.count - 1]) { toks.removeLast() }
        while toks.count > 1, junk(toks[0]) { toks.removeFirst() }
        return foldConfusables(toks.joined(separator: " "))
    }

    /// ASCII fold covering the characters that appear on Magic cards.
    /// Matches the cases `deunicode` handles for this catalog (`Æther` -> `Aether`).
    static func foldUnicode(_ s: String) -> String {
        var out = ""
        out.reserveCapacity(s.count)
        for scalar in s.unicodeScalars {
            if let mapped = ligatures[scalar] {
                out.append(mapped)
                continue
            }
            let ch = Character(scalar)
            let folded = String(ch).folding(options: .diacriticInsensitive, locale: Locale(identifier: "en_US_POSIX"))
            out.append(folded)
        }
        return out
    }

    private static let ligatures: [Unicode.Scalar: String] = [
        "Æ": "AE", "æ": "ae",
        "Œ": "OE", "œ": "oe",
        "ß": "ss",
        "Ø": "O", "ø": "o",
        "Ð": "D", "ð": "d",
        "Þ": "TH", "þ": "th",
        "Ł": "L", "ł": "l",
        "Đ": "D", "đ": "d",
        "Ħ": "H", "ħ": "h",
        "Ŧ": "T", "ŧ": "t",
        "ı": "i",
        "ĸ": "k",
        "Ŋ": "N", "ŋ": "n",
    ]
}
