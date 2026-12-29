// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import XCTest
@testable import Mtgcat

final class NormalizeTests: XCTestCase {
    func testFoldsAccentsAndPunctuation() {
        XCTAssertEqual(Normalize.normalize("Lim-Dûl's Vault"), "lim duls vault")
        XCTAssertEqual(Normalize.normalize("Æther Vial"), "aether vial")
        XCTAssertEqual(Normalize.normalize("Fire // Ice"), "fire ice")
        XCTAssertEqual(Normalize.normalize("  Urza's   Saga "), "urzas saga")
    }

    func testStripsOCRJunk() {
        XCTAssertEqual(Normalize.cleanOCR("| Lightning Bolt @ R"), "lightning bolt")
        XCTAssertEqual(Normalize.cleanOCR("Bo1t"), "bolt")
        XCTAssertEqual(Normalize.cleanOCR("Strix Serenade 4"), "strix serenade")
        XCTAssertEqual(Normalize.cleanOCR("Fog"), "fog")
    }
}
