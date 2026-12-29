// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import CoreImage
import UIKit
import Vision

struct OCRRead {
    var title: String
    var collector: String
    var titleConfidence: Float
    var orient: String
}

enum CardOCR {
    /// MTG card aspect ratio 63 × 88 mm.
    static let cardAspect: CGFloat = 63.0 / 88.0

    /// Rectangle of the framing overlay in a portrait preview of `size`.
    static func overlayRect(in size: CGSize) -> CGRect {
        let maxW = size.width * 0.78
        let maxH = size.height * 0.62
        var w = maxW
        var h = w / cardAspect
        if h > maxH {
            h = maxH
            w = h * cardAspect
        }
        return CGRect(x: (size.width - w) / 2, y: (size.height - h) / 2 - size.height * 0.04, width: w, height: h)
    }

    static func read(image: CGImage) -> OCRRead {
        let upright = recognize(image)
        let flipped = rotate180(image).flatMap { recognize($0) }
        let a = score(upright)
        let b = flipped.map(score) ?? -1
        if let flipped, b > a {
            return OCRRead(title: flipped.title, collector: flipped.collector, titleConfidence: flipped.titleConfidence, orient: "upside_down")
        }
        return OCRRead(title: upright.title, collector: upright.collector, titleConfidence: upright.titleConfidence, orient: "upright")
    }

    static func cropCard(from pixelBuffer: CVPixelBuffer, previewSize: CGSize) -> CGImage? {
        let ci = CIImage(cvPixelBuffer: pixelBuffer)
        let imgSize = ci.extent.size
        // The preview is aspect-fill of the portrait buffer. Map the overlay back onto the buffer.
        let overlay = overlayRect(in: previewSize)
        let scale = max(previewSize.width / imgSize.width, previewSize.height / imgSize.height)
        let drawn = CGSize(width: imgSize.width * scale, height: imgSize.height * scale)
        let origin = CGPoint(x: (previewSize.width - drawn.width) / 2, y: (previewSize.height - drawn.height) / 2)
        let x = (overlay.minX - origin.x) / scale
        let yTop = (overlay.minY - origin.y) / scale
        let w = overlay.width / scale
        let h = overlay.height / scale
        // CIImage origin is bottom-left.
        let y = imgSize.height - yTop - h
        let rect = CGRect(x: x, y: y, width: w, height: h).intersection(ci.extent)
        guard rect.width > 8, rect.height > 8 else { return nil }
        let cropped = ci.cropped(to: rect)
        let ctx = CIContext(options: [.useSoftwareRenderer: false])
        return ctx.createCGImage(cropped, from: cropped.extent)
    }

    static func cgImage(from ui: UIImage) -> CGImage? {
        if let cg = ui.cgImage { return cg }
        let ctx = CIContext()
        guard let ci = CIImage(image: ui) else { return nil }
        return ctx.createCGImage(ci, from: ci.extent)
    }

    private static func recognize(_ image: CGImage) -> (title: String, collector: String, titleConfidence: Float) {
        let titleRect = CGRect(x: 0.06, y: 0.86, width: 0.78, height: 0.12)
        let collectorRect = CGRect(x: 0.02, y: 0.00, width: 0.70, height: 0.12)
        let title = recognizeRegion(image, roi: titleRect)
        let collector = recognizeRegion(image, roi: collectorRect)
        return (title.text, collector.text, title.confidence)
    }

    private static func recognizeRegion(_ image: CGImage, roi: CGRect) -> (text: String, confidence: Float) {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        request.recognitionLanguages = ["en-US"]
        request.regionOfInterest = roi
        let handler = VNImageRequestHandler(cgImage: image, orientation: .up, options: [:])
        do {
            try handler.perform([request])
        } catch {
            return ("", 0)
        }
        let obs = request.results ?? []
        var lines: [String] = []
        var conf: Float = 0
        var n: Float = 0
        for o in obs {
            guard let top = o.topCandidates(1).first else { continue }
            lines.append(top.string)
            conf += top.confidence
            n += 1
        }
        return (lines.joined(separator: "\n"), n == 0 ? 0 : (conf / n) * 100)
    }

    private static func score(_ r: (title: String, collector: String, titleConfidence: Float)) -> Float {
        Float(r.title.filter(\.isLetter).count) + r.titleConfidence / 10
    }

    private static func rotate180(_ image: CGImage) -> CGImage? {
        let w = image.width, h = image.height
        guard let ctx = CGContext(
            data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
            space: image.colorSpace ?? CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        ctx.translateBy(x: CGFloat(w), y: CGFloat(h))
        ctx.rotate(by: .pi)
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        return ctx.makeImage()
    }
}
