// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Duplicate suppression matching `--unique` with `--set`.
enum UniqueKey: Hashable {
    case name(String)
    case print(String, String, String)

    var name: String {
        switch self {
        case .name(let n), .print(let n, _, _): return n
        }
    }
}

enum Unique {
    static func key(name: String, set: String?, collectorNumber: String?, confidence: String?) -> UniqueKey {
        let n = Normalize.normalize(name)
        if let s = set, let c = collectorNumber, confidence == "exact", !s.isEmpty {
            return .print(n, s.lowercased(), c.lowercased())
        }
        return .name(n)
    }

    static func isSeen(_ key: UniqueKey, seen: Set<UniqueKey>, names: Set<String>) -> Bool {
        switch key {
        case .name(let n):
            return names.contains(n)
        case .print:
            return seen.contains(key) || seen.contains(.name(key.name))
        }
    }
}
