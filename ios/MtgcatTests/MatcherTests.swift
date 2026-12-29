// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import XCTest
@testable import Mtgcat

final class MatcherTests: XCTestCase {
    let catalog = Catalog.fixture()

    func testOCRDistanceDiscountsConfusions() {
        XCTAssertEqual(Matcher.ocrDistance("xyz", "xyz"), 0)
        XCTAssertEqual(Matcher.ocrDistance("essence", "gssence"), 0.5)
        XCTAssertEqual(Matcher.ocrDistance("filter", "filcer"), 0.5)
        for (a, b) in [("lightning bolt", "lightning colt"), ("fog", "frog"), ("abc", "bac"), ("", "abc"), ("serra angel", "sera angle")] {
            let plain = Float(Matcher.damerauLevenshtein(a, b))
            let d = Matcher.ocrDistance(a, b)
            XCTAssertLessThanOrEqual(d, plain, "\(a) \(b)")
            XCTAssertGreaterThanOrEqual(d, plain / 2, "\(a) \(b)")
        }
    }

    func testExactMatchScoresOne() {
        let m = Matcher.bestMatches(catalog, raw: "Lightning Bolt")
        XCTAssertEqual(m.best?.id.name, "Lightning Bolt")
        XCTAssertLessThan(m.runnerUp, 1)
    }

    func testOCRTyposStillMatch() {
        let cases = [
            ("Lightnmg Bo1t", "Lightning Bolt"),
            ("Strix Serenacle", "Strix Serenade"),
            ("Counterspel1", "Counterspell"),
            ("Shivan Dragon ® 4", "Shivan Dragon"),
            ("Lim-Dul's Vault", "Lim-Dûl's Vault"),
            ("Counterspel", "Counterspell"),
            ("SerraAngel", "Serra Angel"),
            ("Aether Vial", "Æther Vial"),
        ]
        for (raw, want) in cases {
            let m = Matcher.bestMatches(catalog, raw: raw)
            XCTAssertEqual(m.best?.id.name, want, "raw \(raw)")
            XCTAssertGreaterThan(m.score, 0.8, "raw \(raw) score \(m.score)")
        }
    }

    func testTrailingManaJunkUsesPrefixRule() {
        let m = Matcher.bestMatches(catalog, raw: "Serra Angel 3ww")
        XCTAssertEqual(m.best?.id.name, "Serra Angel")
        XCTAssertGreaterThan(m.score, 0.75)
    }

    func testCardNameBeatsIdenticalFaceName() {
        let m = Matcher.bestMatches(catalog, raw: "Lightning Bolt")
        XCTAssertEqual(m.best?.id.name, "Lightning Bolt")
    }

    func testStrictModeRejectsInventedSuffix() {
        XCTAssertGreaterThan(Matcher.bestMatches(catalog, raw: "Serra Angel Golem").score, 0.85)
        XCTAssertLessThan(Matcher.bestMatchesStrict(catalog, raw: "Serra Angel Golem").score, 0.75)
    }

    func testFaceNamesMapToCanonical() {
        let m = Matcher.bestMatches(catalog, raw: "Delver of Secrets")
        XCTAssertEqual(m.best?.id.name, "Delver of Secrets // Insectile Aberration")
        XCTAssertEqual(m.best?.id.face, "Delver of Secrets")
    }

    func testSimilarNamesHaveSmallMargin() {
        let m = Matcher.bestMatches(catalog, raw: "Lightning")
        XCTAssertLessThan(m.margin, 0.1)
        let clear = Matcher.bestMatches(catalog, raw: "Lightning Bolt")
        XCTAssertGreaterThan(clear.margin, 0.2)
    }

    func testGarbageScoresLow() {
        XCTAssertLessThan(Matcher.bestMatches(catalog, raw: "xq zzkv wpt").score, 0.5)
        XCTAssertNil(Matcher.bestMatches(catalog, raw: "").best)
    }

    func testConfidenceRule() {
        let rule = ConfidenceRule()
        let clear = Matcher.bestMatches(catalog, raw: "Lightning Bolt")
        XCTAssertTrue(rule.isConfident(ocrConf: 80, match: clear))
        XCTAssertTrue(rule.isStrong(match: clear))
        let vague = Matcher.bestMatches(catalog, raw: "Lightning")
        XCTAssertFalse(rule.isConfident(ocrConf: 80, match: vague))
    }
}
