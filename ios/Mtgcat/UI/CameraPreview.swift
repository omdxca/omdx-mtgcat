// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import AVFoundation
import SwiftUI
import UIKit

struct CameraPreview: UIViewRepresentable {
    let session: AVCaptureSession

    func makeUIView(context: Context) -> PreviewView {
        let v = PreviewView()
        v.previewLayer.session = session
        v.previewLayer.videoGravity = .resizeAspectFill
        return v
    }

    func updateUIView(_ uiView: PreviewView, context: Context) {
        uiView.previewLayer.session = session
    }
}

final class PreviewView: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
}

/// Card-shaped framing overlay (63 × 88).
struct CardFrameOverlay: View {
    var state: ScanPipeline.OverlayState

    var body: some View {
        GeometryReader { geo in
            let r = CardOCR.overlayRect(in: geo.size)
            let color: Color = {
                switch state {
                case .searching: return .white.opacity(0.85)
                case .reading: return .yellow
                case .confident: return .green
                }
            }()
            RoundedRectangle(cornerRadius: 10)
                .stroke(color, lineWidth: 3)
                .frame(width: r.width, height: r.height)
                .position(x: r.midX, y: r.midY)
            // Title strip hint
            Rectangle()
                .stroke(Color.cyan.opacity(0.8), lineWidth: 1)
                .frame(width: r.width * 0.78, height: r.height * 0.10)
                .position(x: r.midX - r.width * 0.04, y: r.minY + r.height * 0.08)
        }
        .allowsHitTesting(false)
    }
}
