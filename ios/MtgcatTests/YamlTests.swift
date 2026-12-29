// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import XCTest
@testable import Mtgcat

final class YamlTests: XCTestCase {
    func testQuotesCollectorNumbersAndURLs() {
        XCTAssertFalse(Yaml.plainOK("71"))
        XCTAssertFalse(Yaml.plainOK("yes"))
        XCTAssertTrue(Yaml.plainOK("Strix Serenade"))
        XCTAssertEqual(Yaml.scalar(.string("71")), "\"71\"")
        XCTAssertEqual(Yaml.scalar(.string("mh3")), "mh3")
    }

    func testCardEventMatchesMtgcatShape() {
        var card = ScannedCard(
            name: "Strix Serenade",
            oracleId: "7ca3aa03-e62d-464a-9111-e754abe17f76",
            score: 0.835,
            ocrConf: 0,
            votes: 2,
            reader: "vision",
            method: "text",
            set: "mh3",
            collectorNumber: "71",
            setExact: false,
            setConfidence: "unknown",
            scryfallURI: "https://scryfall.com/card/mh3/71/strix-serenade",
            orient: "upright",
            session: 1,
            ts: 1796857167.744
        )
        card.priceFields = [
            "scope": .string("all_prints"),
            "print_count": .int(4),
            "priced_count": .int(3),
            "usd_min": .double(1.85),
            "usd_max": .double(4.77),
        ]
        let yaml = YAMLExport.document([card])
        XCTAssertTrue(yaml.hasPrefix("- event: card\n"), yaml)
        XCTAssertTrue(yaml.contains("  name: Strix Serenade\n"), yaml)
        XCTAssertTrue(yaml.contains("  oracle_id: \"7ca3aa03-e62d-464a-9111-e754abe17f76\"\n"), yaml)
        XCTAssertTrue(yaml.contains("  collector_number: \"71\"\n"), yaml)
        XCTAssertTrue(yaml.contains("  set: mh3\n"), yaml)
        XCTAssertTrue(yaml.contains("  set_confidence: unknown\n"), yaml)
        XCTAssertTrue(yaml.contains("  scryfall: "), yaml)
        XCTAssertTrue(yaml.contains("  price:\n"), yaml)
        XCTAssertTrue(yaml.contains("    scope: all_prints\n"), yaml)
        XCTAssertFalse(yaml.contains("---"), yaml)
        XCTAssertTrue(yaml.contains("  ts: "), yaml)
    }

    func testTwoCardsAreOneSequence() {
        let a = ScannedCard(name: "Fog", oracleId: "a", score: 1, ocrConf: 90, votes: 3, session: 1, ts: 1)
        let b = ScannedCard(name: "Opt", oracleId: "b", score: 1, ocrConf: 90, votes: 3, session: 2, ts: 2)
        let yaml = YAMLExport.document([a, b])
        XCTAssertEqual(yaml.components(separatedBy: "- event: card").count - 1, 2)
        XCTAssertTrue(yaml.contains("name: Fog"))
        XCTAssertTrue(yaml.contains("name: Opt"))
    }

    func testLinkHelpers() {
        XCTAssertEqual(Link.slug("Fire // Ice"), "fire-ice")
        XCTAssertEqual(Link.slug("Lim-Dûl's Vault"), "lim-duls-vault")
        XCTAssertEqual(Link.searchQuery(name: "Hymn to Tourach", set: "fem", collectorNumber: "38c"), "!\"Hymn to Tourach\" s:fem cn:\"38c\"")
        XCTAssertEqual(Link.cardURL(set: "fem", collectorNumber: "38c"), "https://scryfall.com/card/fem/38c")
        XCTAssertEqual(Link.shorten("https://scryfall.com/card/mh3/1/fire-ice?utm_source=api"), "card/mh3/1/fire-ice")
    }
}
