// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Combine
import CoreMedia
import UIKit

@MainActor
final class ScanPipeline: ObservableObject {
    @Published var status = "Point the camera at a card."
    @Published var guess = ""
    @Published var lastName = ""
    @Published var lastPrice = ""
    @Published var overlayColor = OverlayState.searching
    @Published var busy = false

    enum OverlayState { case searching, reading, confident }

    let camera = CameraSession()
    let store: ScanStore
    let catalogStore: CatalogStore
    let prices: PriceService

    private var catalog: Catalog?
    private var voter = Voter()
    private var session = 1
    private var lastFrame = Date.distantPast
    private var lastHit = Date.distantPast
    private var processing = false
    private let rule = ConfidenceRule()
    private var previewSize = CGSize(width: 390, height: 844)

    init(store: ScanStore, catalogStore: CatalogStore) {
        self.store = store
        self.catalogStore = catalogStore
        self.prices = PriceService(store: catalogStore)
        camera.onFrame = { [weak self] buf in
            Task { @MainActor in self?.handle(buf) }
        }
    }

    func setPreviewSize(_ size: CGSize) { previewSize = size }

    func reloadCatalog() {
        catalog = try? catalogStore.load()
        if catalog == nil {
            status = "Download the card catalog before scanning."
        }
    }

    func start() {
        reloadCatalog()
        camera.start()
    }

    func stop() { camera.stop() }

    func scanPhoto(_ image: UIImage) {
        guard let cg = CardOCR.cgImage(from: image) else { return }
        Task { await process(image: cg) }
    }

    private func handle(_ sample: CMSampleBuffer) {
        let now = Date()
        if now.timeIntervalSince(lastHit) > 1.6, voter.leader() != nil {
            voter.reset()
            session += 1
            overlayColor = .searching
            guess = ""
        }
        guard now.timeIntervalSince(lastFrame) > 0.35, !processing else { return }
        lastFrame = now
        guard let pb = CMSampleBufferGetImageBuffer(sample),
              let cg = CardOCR.cropCard(from: pb, previewSize: previewSize) else { return }
        processing = true
        Task {
            await process(image: cg)
            processing = false
        }
    }

    private func process(image: CGImage) async {
        guard let catalog else {
            status = "Download the card catalog before scanning."
            return
        }
        overlayColor = .reading
        let ocr = await Task.detached(priority: .userInitiated) { CardOCR.read(image: image) }.value
        if ocr.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            status = "No title read. Fill the frame with the card."
            overlayColor = .searching
            return
        }
        lastHit = Date()
        let match = Matcher.bestMatches(catalog, raw: ocr.title.replacingOccurrences(of: "\n", with: " "))
        guess = match.best.map { "\($0.id.name)  \(String(format: "%.2f", $0.score))" } ?? ocr.title
        guard rule.isConfident(ocrConf: ocr.titleConfidence, match: match), let best = match.best else {
            status = "Reading… \(ocr.title)"
            return
        }
        overlayColor = .confident
        let strong = rule.isStrong(match: match)
        if let event = voter.observe(best.id, strong: strong) {
            await accept(event: event, match: match, ocr: ocr, catalog: catalog)
        } else if let lead = voter.leader() {
            status = "\(lead.0) (\(lead.1))"
        }
    }

    private func accept(event: VoteEvent, match: MatchResult, ocr: OCRRead, catalog: Catalog) async {
        let id: CardIdentity
        let votes: UInt32
        let previous: String?
        let kind: String
        switch event {
        case .card(let i, let v):
            id = i; votes = v; previous = nil; kind = "card"
        case .corrected(let i, let prev, let v, _):
            id = i; votes = v; previous = prev; kind = "corrected"
        }
        let set = SetMatch.resolve(catalog: catalog, name: id.name, collectorText: ocr.collector)
        var card = ScannedCard(
            event: kind,
            name: id.name,
            oracleId: id.oracleId,
            face: id.face,
            score: Double(match.score),
            ocrConf: Double(ocr.titleConfidence),
            votes: Int(votes),
            set: set?.set,
            collectorNumber: set?.collectorNumber,
            setExact: set?.setExact,
            setConfidence: set?.setConfidence,
            setCandidates: set?.setCandidates ?? [],
            setResolvedBy: set?.setResolvedBy,
            scryfallURI: set.map { Link.printURL(set: $0.set, collectorNumber: $0.collectorNumber, name: id.name) } ?? catalog.cardURL(id),
            scryfall: set.map { Link.searchQuery(name: id.name, set: $0.set, collectorNumber: $0.collectorNumber) },
            scryfallURL: set.map { Link.cardURL(set: $0.set, collectorNumber: $0.collectorNumber) },
            orient: ocr.orient,
            session: session,
            printingId: set?.printingId,
            previous: previous
        )
        lastName = id.name + (set?.suffix() ?? "")
        status = lastName
        if kind == "corrected" {
            store.replaceLast(session: session, with: card)
        } else if !store.add(card) {
            status = "\(id.name) already on the list"
            lastPrice = store.cards.last(where: { $0.name == id.name })?.priceText ?? ""
            return
        }
        let lookup = PriceMath.lookup(for: card)
        switch await prices.lookup(lookup) {
        case .success(let report):
            card.priceText = report.text()
            card.priceShort = report.shortUSD()
            card.priceUSD = report.totalUSD()
            card.priceFields = report.fields().mapValues(PriceJSON.from)
            store.update(card)
            lastPrice = report.text()
        case .failure:
            lastPrice = "price unavailable"
        }
    }
}
