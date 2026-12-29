// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Ordered YAML values matching mtgcat's `--format yaml` writer (`src/format.rs`).
indirect enum YamlValue: Equatable {
    case string(String)
    case int(Int)
    case double(Double)
    case bool(Bool)
    case null
    case array([YamlValue])
    case object([String: YamlValue])
    /// Insertion-ordered object. Dictionaries in Swift are unordered, so card records use this.
    case ordered([(String, YamlValue)])

    static func == (lhs: YamlValue, rhs: YamlValue) -> Bool {
        switch (lhs, rhs) {
        case (.string(let a), .string(let b)): return a == b
        case (.int(let a), .int(let b)): return a == b
        case (.double(let a), .double(let b)): return a == b
        case (.bool(let a), .bool(let b)): return a == b
        case (.null, .null): return true
        case (.array(let a), .array(let b)): return a == b
        case (.object(let a), .object(let b)): return a == b
        case (.ordered(let a), .ordered(let b)):
            return a.count == b.count && zip(a, b).allSatisfy { $0.0 == $1.0 && $0.1 == $1.1 }
        default: return false
        }
    }
}

enum Yaml {
    /// Strings that YAML could misread (`"71"`, `yes`, punctuation) are double-quoted.
    static func plainOK(_ s: String) -> Bool {
        guard let first = s.first, first.isASCII, first.isLetter else { return false }
        let allowed = s.allSatisfy { c in
            c.isASCII && (c.isLetter || c.isNumber || c == " " || c == "_" || c == "." || c == "/" || c == "-")
        }
        if !allowed || s.hasSuffix(" ") || s.contains("  ") { return false }
        let reserved: Set<String> = ["true", "false", "null", "yes", "no", "on", "off", "y", "n"]
        return !reserved.contains(s.lowercased())
    }

    static func scalar(_ v: YamlValue) -> String {
        switch v {
        case .null: return "null"
        case .bool(let b): return b ? "true" : "false"
        case .int(let n): return String(n)
        case .double(let n):
            if n.rounded() == n && abs(n) < 1e15 { return String(format: "%.1f", n) == String(n) ? String(n) : formatNumber(n) }
            return formatNumber(n)
        case .string(let s) where plainOK(s): return s
        case .string(let s): return jsonString(s)
        case .array, .object, .ordered: return ""
        }
    }

    static func formatNumber(_ n: Double) -> String {
        // Match serde_json: 0.25 stays 0.25, 2 stays 2.0 when it was a float in JSON...
        // mtgcat writes JSON numbers via serde_json Number, so 0.25 -> "0.25", 2.0 -> "2.0"?
        // serde_json writes 2.0 as 2.0. Integers that came from JSON integers stay integers.
        // Price fields are rounded to cents and inserted as JSON numbers, so 2.03 stays 2.03
        // and 2.0 becomes 2.0.
        if n == n.rounded() && abs(n) < Double(Int.max) {
            // serde_json::json!(2.0) writes 2.0
            return String(format: "%.1f", n)
        }
        var s = String(n)
        if s.contains("e") || s.contains("E") {
            s = String(format: "%g", n)
        }
        return s
    }

    static func jsonString(_ s: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: s, options: [.fragmentsAllowed])
        return String(data: data, encoding: .utf8) ?? "\"\""
    }

    static func write(_ v: YamlValue, indent: Int, into out: inout String) {
        let pad = String(repeating: " ", count: indent)
        switch v {
        case .ordered(let pairs):
            writeObject(pairs, indent: indent, pad: pad, into: &out)
        case .object(let m):
            writeObject(m.map { ($0.key, $0.value) }, indent: indent, pad: pad, into: &out)
        case .array(let a):
            for item in a {
                switch item {
                case .ordered(let o) where !o.isEmpty:
                    var inner = ""
                    write(item, indent: indent + 2, into: &inner)
                    out += "\(pad)- \(inner.dropFirst(indent + 2))"
                case .object(let o) where !o.isEmpty:
                    var inner = ""
                    write(item, indent: indent + 2, into: &inner)
                    out += "\(pad)- \(inner.dropFirst(indent + 2))"
                case .ordered, .object:
                    out += "\(pad)- {}\n"
                case .array:
                    out += "\(pad)- \(jsonArray(item))\n"
                default:
                    out += "\(pad)- \(scalar(item))\n"
                }
            }
        default:
            out += "\(pad)\(scalar(v))\n"
        }
    }

    private static func writeObject(_ pairs: [(String, YamlValue)], indent: Int, pad: String, into out: inout String) {
        for (k, val) in pairs {
            let key = scalar(.string(k))
            switch val {
            case .ordered(let o) where !o.isEmpty:
                out += "\(pad)\(key):\n"
                write(val, indent: indent + 2, into: &out)
            case .object(let o) where !o.isEmpty:
                out += "\(pad)\(key):\n"
                write(val, indent: indent + 2, into: &out)
            case .array(let a) where !a.isEmpty:
                out += "\(pad)\(key):\n"
                write(val, indent: indent, into: &out)
            case .ordered, .object:
                out += "\(pad)\(key): {}\n"
            case .array:
                out += "\(pad)\(key): []\n"
            default:
                out += "\(pad)\(key): \(scalar(val))\n"
            }
        }
    }

    private static func jsonArray(_ v: YamlValue) -> String {
        // Nested arrays are rare; dump as JSON.
        guard case .array(let a) = v else { return "[]" }
        let parts = a.map { item -> String in
            switch item {
            case .string(let s): return jsonString(s)
            case .int(let n): return String(n)
            case .double(let n): return formatNumber(n)
            case .bool(let b): return b ? "true" : "false"
            default: return "null"
            }
        }
        return "[\(parts.joined(separator: ","))]"
    }

    /// One top-level sequence of card events, the same shape as `cards.yaml`.
    static func document(_ items: [YamlValue]) -> String {
        var s = ""
        write(.array(items), indent: 0, into: &s)
        return s
    }
}
