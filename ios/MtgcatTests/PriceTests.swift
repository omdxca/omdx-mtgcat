// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import XCTest
@testable import Mtgcat

final class PriceTests: XCTestCase {
    func pp(_ usd: Double?, _ foil: Double?) -> PrintPrice {
        PrintPrice(id: "i", set: "s", collectorNumber: "1", usd: usd, usdFoil: foil, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil)
    }

    func pr(_ id: String, _ set: String, _ cn: String, _ usd: Double?, _ foil: Double?) -> PrintPrice {
        PrintPrice(id: id, set: set, collectorNumber: cn, usd: usd, usdFoil: foil, usdEtched: nil, eur: nil, eurFoil: nil, tix: nil)
    }

    func bolt() -> [PrintPrice] {
        [
            pr("lea", "lea", "161", 698.23, nil),
            pr("m11-a", "m11", "149", 1.50, 4.0),
            pr("m11-b", "m11", "149s", nil, 9.0),
            pr("m11-c", "m11", "150", 2.25, nil),
            pr("2x2", "2x2", "117", 0.62, nil),
            pr("sld", "sld", "901", nil, 13.94),
        ]
    }

    func testParsesACard() throws {
        let json = """
        {"id":"42ac5ac7-b2f9-4e6f-af41-7e42ac816374","set":"mh3","collector_number":"71","prices":{"usd":"2.03","usd_foil":"3.03","usd_etched":null,"eur":"2.05","eur_foil":"2.88","tix":"0.02"}}
        """
        let obj = try JSONSerialization.jsonObject(with: Data(json.utf8)) as! [String: Any]
        let p = PriceMath.parseCard(obj)!
        XCTAssertEqual(p.set, "mh3")
        XCTAssertEqual(p.collectorNumber, "71")
        XCTAssertEqual(p.usd, 2.03)
        XCTAssertEqual(p.usdFoil, 3.03)
        XCTAssertNil(p.usdEtched)
        XCTAssertEqual(p.eur, 2.05)
        XCTAssertEqual(p.tix, 0.02)
    }

    func testNullPriceStaysNil() {
        XCTAssertEqual(PriceMath.money("0.25"), 0.25)
        XCTAssertNil(PriceMath.money(nil))
        XCTAssertNil(PriceMath.money("n/a"))
    }

    func testSpreadIgnoresNulls() {
        let v = [pp(2.03, 3.03), pp(1.85, 2.66), pp(nil, 5.78), pp(4.77, 13.16)]
        let s = PriceMath.spread(v)
        XCTAssertEqual(s.prints, 4)
        XCTAssertEqual(s.priced, 3)
        XCTAssertEqual(s.usd, PriceRange(min: 1.85, max: 4.77))
        XCTAssertEqual(s.usdFoil, PriceRange(min: 2.66, max: 13.16))
        XCTAssertNil(s.usdEtched)
    }

    func testTextForOnePrinting() {
        func r(_ p: PrintPrice) -> String { PriceReport(scope: .print, prints: [p], origin: nil).text() }
        XCTAssertEqual(r(pp(1.23, 4.56)), "$1.23 (foil $4.56)")
        XCTAssertEqual(r(pp(1.2, nil)), "$1.20")
        XCTAssertEqual(r(pp(nil, 5.78)), "no USD price (foil $5.78)")
        XCTAssertEqual(r(pp(nil, nil)), "no price listed")
        XCTAssertEqual(PriceReport(scope: .print, prints: [], origin: nil).text(), "no price found")
    }

    func testTextForASpread() {
        func many(_ v: [PrintPrice]) -> String { PriceReport(scope: .allPrints, prints: v, origin: nil).text() }
        XCTAssertEqual(many([pp(0.25, 0.6), pp(14.99, 40.0), pp(3.0, nil)]), "$0.25–$14.99 across 3 prints (foil $0.60–$40.00)")
        XCTAssertEqual(many([pp(0.25, nil), pp(nil, nil), pp(1.0, nil)]), "$0.25–$1.00 across 3 prints (2 priced)")
        XCTAssertEqual(many([pp(2.0, nil), pp(2.0, nil)]), "$2.00 across 2 prints")
        XCTAssertEqual(many([pp(2.0, nil)]), "$2.00 across 1 print")
        XCTAssertEqual(many([]), "no prints found")
    }

    func testShortUSD() {
        XCTAssertEqual(PriceReport(scope: .print, prints: [pp(1.234, 5)], origin: nil).shortUSD(), "$1.23")
        XCTAssertEqual(PriceReport(scope: .print, prints: [pp(nil, 5)], origin: nil).shortUSD(), "foil $5.00")
        XCTAssertEqual(PriceReport(scope: .allPrints, prints: [pp(0.25, nil), pp(14.99, nil)], origin: nil).shortUSD(), "$0.25-$14.99")
    }

    func testMatchedSetPrices() {
        let l = PriceLookup.set(name: "Lightning Bolt", set: "m11", collectorNumber: "150")
        let r = PriceReport(scope: .print, prints: PriceMath.narrow(l, prints: bolt()), origin: nil)
        XCTAssertEqual(r.prints.first?.id, "m11-c")
        XCTAssertEqual(r.text(), "$2.25")

        let l2 = PriceLookup.set(name: "Lightning Bolt", set: "M11", collectorNumber: nil)
        let r2 = PriceReport(scope: .print, prints: PriceMath.narrow(l2, prints: bolt()), origin: nil)
        XCTAssertEqual(r2.prints.first?.id, "m11-a")
        XCTAssertEqual(r2.shortUSD(), "$1.50")

        let l3 = PriceLookup.set(name: "Lightning Bolt", set: "sld", collectorNumber: nil)
        let r3 = PriceReport(scope: .print, prints: PriceMath.narrow(l3, prints: bolt()), origin: nil)
        XCTAssertEqual(r3.shortUSD(), "foil $13.94")
        XCTAssertEqual(r3.text(), "no USD price (foil $13.94)")
    }

    func testExactNameQuery() {
        XCTAssertEqual(PriceMath.exactNameQuery("Strix Serenade"), "!\"Strix Serenade\"")
        XCTAssertEqual(PriceMath.exactNameQuery("\"Ach! Hans, Run!\""), "!\"\\\"Ach! Hans, Run!\\\"\"")
    }

    func testLookupForScannedCard() {
        var card = ScannedCard(name: "Fog", oracleId: "x", score: 1, ocrConf: 90, votes: 2, session: 1)
        XCTAssertEqual(PriceMath.lookup(for: card), .name("Fog"))
        card.set = "m10"
        card.collectorNumber = "1"
        card.setConfidence = "exact"
        card.printingId = "pid"
        XCTAssertEqual(PriceMath.lookup(for: card), .print("pid"))
        card.setConfidence = "ambiguous"
        card.setCandidates = ["m10 #1", "m10 #2"]
        XCTAssertEqual(PriceMath.lookup(for: card), .print("pid"))
        card.setCandidates = ["m10 #1", "m11 #2"]
        XCTAssertEqual(PriceMath.lookup(for: card), .name("Fog"))
    }
}
