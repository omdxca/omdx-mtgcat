// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import PhotosUI
import SwiftUI

struct ScanView: View {
    @ObservedObject var pipeline: ScanPipeline
    @ObservedObject var store: ScanStore
    @State private var photoItem: PhotosPickerItem?

    var body: some View {
        ZStack {
            if pipeline.camera.authorized && pipeline.camera.unavailableReason == nil {
                CameraPreview(session: pipeline.camera.session)
                    .ignoresSafeArea()
            } else {
                Color.black.ignoresSafeArea()
                VStack(spacing: 12) {
                    Text(pipeline.camera.unavailableReason ?? "Starting camera…")
                        .foregroundStyle(.white)
                        .multilineTextAlignment(.center)
                        .padding()
                    PhotosPicker(selection: $photoItem, matching: .images) {
                        Label("Scan a photo", systemImage: "photo")
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
            CardFrameOverlay(state: pipeline.overlayColor)
            VStack {
                HStack {
                    Text(String(format: "Total $%.2f", store.runningTotal))
                        .font(.headline)
                        .padding(8)
                        .background(.black.opacity(0.55))
                        .foregroundStyle(.white)
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                    Spacer()
                    Text("Unique: \(store.uniqueCount)")
                        .font(.headline)
                        .padding(8)
                        .background(.black.opacity(0.55))
                        .foregroundStyle(.white)
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                    Button {
                        pipeline.camera.toggleTorch()
                    } label: {
                        Image(systemName: pipeline.camera.torchOn ? "flashlight.on.fill" : "flashlight.off.fill")
                            .padding(10)
                            .background(.black.opacity(0.55))
                            .foregroundStyle(.white)
                            .clipShape(Circle())
                    }
                }
                .padding()
                Spacer()
                VStack(alignment: .leading, spacing: 4) {
                    Text(pipeline.status).font(.headline)
                    if !pipeline.guess.isEmpty { Text("guess: \(pipeline.guess)").font(.caption) }
                    if !pipeline.lastName.isEmpty { Text(pipeline.lastName).font(.title3.bold()) }
                    if !pipeline.lastPrice.isEmpty { Text(pipeline.lastPrice).font(.body) }
                }
                .foregroundStyle(.white)
                .padding()
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(.black.opacity(0.6))
            }
        }
        .background(
            GeometryReader { g in
                Color.clear.onAppear { pipeline.setPreviewSize(g.size) }
                    .onChange(of: g.size) { _, s in pipeline.setPreviewSize(s) }
            }
        )
        .onAppear { pipeline.start() }
        .onDisappear { pipeline.stop() }
        .onChange(of: photoItem) { _, item in
            Task {
                if let data = try? await item?.loadTransferable(type: Data.self), let img = UIImage(data: data) {
                    pipeline.scanPhoto(img)
                }
            }
        }
    }
}
