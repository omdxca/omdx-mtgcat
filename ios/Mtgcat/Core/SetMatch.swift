// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation

/// Which printing a scan resolved to. Mirrors mtgcat's `SetInfo`.
struct SetInfo: Equatable {
    var set: String
    var collectorNumber: String
    var setExact: Bool
    /// "exact", "ambiguous" or "unknown"
    var setConfidence: String
    var setCandidates: [String]
    var setResolvedBy: String?
    var printingId: String?

    func suffix() -> String {
        let me = "\(set) #\(collectorNumber)"
        switch setConfidence {
        case "ambiguous":
            let others = setCandidates.filter { $0 != me }
            var s = others.prefix(4).joined(separator: ", ")
            if others.count > 4 { s += ", +\(others.count - 4) more" }
            return " (\(me) or: \(s))"
        case "unknown":
            return " (\(me)?)"
        default:
            return " (\(me))"
        }
    }
}

enum SetMatch {
    /// Resolve a printing from the card name and the collector-line OCR.
    ///
    /// - Unique set + collector number: `exact`.
    /// - Several printings still possible: `ambiguous`, candidates listed.
    /// - Collector line unread, but the catalog knows the printings: `unknown`
    ///   with the most recent printing as the guess (same idea as a picture
    ///   index built without the list of every printing).
    /// - No printings in the catalog: no set.
    static func resolve(catalog: Catalog, name: String, collectorText: String) -> SetInfo? {
        let prints = catalog.printings(named: name)
        guard !prints.isEmpty else { return nil }
        let labels = prints.map(\.label)
        let read = Collector.parse(collectorText)
        if let allowed = Collector.collectorAllows(read, labels: labels) {
            let kept = zip(prints, allowed).compactMap { $0.1 ? $0.0 : nil }
            if kept.count == 1 {
                let p = kept[0]
                return SetInfo(
                    set: p.set, collectorNumber: p.collectorNumber, setExact: true,
                    setConfidence: "exact", setCandidates: prints.count > 1 ? labels : [],
                    setResolvedBy: "collector_line", printingId: p.id
                )
            }
            if kept.count > 1 {
                let best = kept[0]
                return SetInfo(
                    set: best.set, collectorNumber: best.collectorNumber, setExact: false,
                    setConfidence: "ambiguous", setCandidates: kept.map(\.label),
                    setResolvedBy: nil, printingId: best.id
                )
            }
            // Read contradicted every printing: leave the set ambiguous rather than wrong.
        }
        // Same illustration across reprints: if every printing shares one illustration, still
        // list them; otherwise the newest printing is a guess.
        let newest = prints.last!
        if prints.count == 1 {
            return SetInfo(
                set: newest.set, collectorNumber: newest.collectorNumber, setExact: true,
                setConfidence: "exact", setCandidates: [], setResolvedBy: nil, printingId: newest.id
            )
        }
        let arts = Set(prints.map(\.illustrationId).filter { !$0.isEmpty })
        if arts.count == 1 {
            return SetInfo(
                set: newest.set, collectorNumber: newest.collectorNumber, setExact: false,
                setConfidence: "ambiguous", setCandidates: labels, setResolvedBy: nil, printingId: newest.id
            )
        }
        return SetInfo(
            set: newest.set, collectorNumber: newest.collectorNumber, setExact: false,
            setConfidence: "unknown", setCandidates: [], setResolvedBy: nil, printingId: newest.id
        )
    }
}
