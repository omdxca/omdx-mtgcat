// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import XCTest
@testable import Mtgcat

final class SetMatchTests: XCTestCase {
    let catalog = Catalog.fixture()

    func testParseModernCollectorLine() {
        let r = Collector.parse("R 0071\nMH3 • EN")
        XCTAssertEqual(r.number, 71)
        XCTAssertEqual(r.set, "mh3")
    }

    func testParseOlderCollectorLine() {
        let r = Collector.parse("071/261 R\nMH3 • EN")
        XCTAssertEqual(r.number, 71)
        XCTAssertEqual(r.total, 261)
        XCTAssertEqual(r.set, "mh3")
    }

    func testExactWhenSetAndNumberAgree() {
        let s = SetMatch.resolve(catalog: catalog, name: "Lightning Bolt", collectorText: "150/249 R\nM11 • EN")
        XCTAssertEqual(s?.set, "m11")
        XCTAssertEqual(s?.collectorNumber, "150")
        XCTAssertEqual(s?.setConfidence, "exact")
        XCTAssertEqual(s?.printingId, "bolt-m11c")
    }

    func testSharedCollectorNumberStaysAmbiguous() {
        let s = SetMatch.resolve(catalog: catalog, name: "Lightning Bolt", collectorText: "149/249 R\nM11 • EN")
        XCTAssertEqual(s?.setConfidence, "ambiguous")
        XCTAssertTrue(s?.setCandidates.contains("m11 #149") ?? false)
        XCTAssertTrue(s?.setCandidates.contains("m11 #149s") ?? false)
    }

    func testAmbiguousWhenOnlySetIsReadAndTwoPrintsShareIt() {
        let s = SetMatch.resolve(catalog: catalog, name: "Lightning Bolt", collectorText: "M11 • EN")
        XCTAssertEqual(s?.setConfidence, "ambiguous")
        XCTAssertGreaterThan(s?.setCandidates.count ?? 0, 1)
        XCTAssertTrue(s?.setCandidates.contains("m11 #149") ?? false)
    }

    func testUnknownWhenCollectorUnread() {
        let s = SetMatch.resolve(catalog: catalog, name: "Lightning Bolt", collectorText: "")
        XCTAssertEqual(s?.setConfidence, "unknown")
    }

    func testSameArtPrintsAreAmbiguousWithoutCollector() {
        let s = SetMatch.resolve(catalog: catalog, name: "Strix Serenade", collectorText: "")
        XCTAssertEqual(s?.setConfidence, "ambiguous")
        XCTAssertEqual(Set(s?.setCandidates ?? []), Set(["mh3 #71", "sld #5"]))
    }

    func testUniqueSuppression() {
        let nameKey = Unique.key(name: "Fog", set: nil, collectorNumber: nil, confidence: nil)
        XCTAssertEqual(nameKey, .name("fog"))
        let printKey = Unique.key(name: "Fog", set: "m10", collectorNumber: "1", confidence: "exact")
        XCTAssertEqual(printKey, .print("fog", "m10", "1"))
        var seen: Set<UniqueKey> = [printKey]
        var names: Set<String> = ["fog"]
        XCTAssertTrue(Unique.isSeen(.name("fog"), seen: seen, names: names))
        XCTAssertTrue(Unique.isSeen(printKey, seen: seen, names: names))
        seen = [printKey]
        names = ["fog"]
        let other = Unique.key(name: "Fog", set: "m11", collectorNumber: "2", confidence: "exact")
        XCTAssertFalse(Unique.isSeen(other, seen: seen, names: names))
        // A name-only sighting covers every printing.
        XCTAssertTrue(Unique.isSeen(other, seen: [.name("fog")], names: ["fog"]))
    }

    func testVotePrintsAfterStrongReads() {
        let v = Voter()
        let id = CardIdentity(name: "Fog", oracleId: "x", face: nil, set: nil)
        XCTAssertNil(v.observe(id, strong: true))
        let ev = v.observe(id, strong: true)
        guard case .card(let got, let votes) = ev else {
            return XCTFail("expected card, got \(String(describing: ev))")
        }
        XCTAssertEqual(got.name, "Fog")
        XCTAssertEqual(votes, 2)
    }
}
