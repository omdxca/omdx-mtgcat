// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import AVFoundation
import Combine
import UIKit

/// Live camera with continuous autofocus and a torch toggle.
final class CameraSession: NSObject, ObservableObject {
    let session = AVCaptureSession()
    @Published var torchOn = false
    @Published var authorized = false
    @Published var unavailableReason: String?
    @Published var running = false

    private let sessionQueue = DispatchQueue(label: "ca.omdx.mtgcat.camera")
    private let videoOutput = AVCaptureVideoDataOutput()
    private var device: AVCaptureDevice?
    var onFrame: ((CMSampleBuffer) -> Void)?

    override init() {
        super.init()
        videoOutput.alwaysDiscardsLateVideoFrames = true
        videoOutput.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
        videoOutput.setSampleBufferDelegate(self, queue: DispatchQueue(label: "ca.omdx.mtgcat.frames"))
    }

    func start() {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            authorized = true
            configureAndStart()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self] ok in
                DispatchQueue.main.async {
                    self?.authorized = ok
                    if ok { self?.configureAndStart() }
                    else { self?.unavailableReason = "Camera access was denied. Enable it in Settings." }
                }
            }
        default:
            authorized = false
            unavailableReason = "Camera access is off. Enable it in Settings to scan cards."
        }
    }

    func stop() {
        sessionQueue.async { [weak self] in
            self?.session.stopRunning()
            DispatchQueue.main.async { self?.running = false }
        }
    }

    func toggleTorch() {
        guard let device, device.hasTorch else { return }
        do {
            try device.lockForConfiguration()
            if device.torchMode == .on {
                device.torchMode = .off
                torchOn = false
            } else {
                try device.setTorchModeOn(level: 0.8)
                torchOn = true
            }
            device.unlockForConfiguration()
        } catch {
            unavailableReason = "Torch: \(error.localizedDescription)"
        }
    }

    private func configureAndStart() {
        sessionQueue.async { [weak self] in
            guard let self else { return }
            self.session.beginConfiguration()
            self.session.sessionPreset = .hd1920x1080
            self.session.inputs.forEach { self.session.removeInput($0) }
            self.session.outputs.forEach { self.session.removeOutput($0) }

            guard let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
                    ?? AVCaptureDevice.default(for: .video) else {
                DispatchQueue.main.async { self.unavailableReason = "No camera on this device. Use a photo instead." }
                self.session.commitConfiguration()
                return
            }
            self.device = device
            do {
                try device.lockForConfiguration()
                if device.isFocusModeSupported(.continuousAutoFocus) {
                    device.focusMode = .continuousAutoFocus
                }
                if device.isExposureModeSupported(.continuousAutoExposure) {
                    device.exposureMode = .continuousAutoExposure
                }
                if device.isWhiteBalanceModeSupported(.continuousAutoWhiteBalance) {
                    device.whiteBalanceMode = .continuousAutoWhiteBalance
                }
                if device.isAutoFocusRangeRestrictionSupported {
                    device.autoFocusRangeRestriction = .near
                }
                device.unlockForConfiguration()
                let input = try AVCaptureDeviceInput(device: device)
                if self.session.canAddInput(input) { self.session.addInput(input) }
                if self.session.canAddOutput(self.videoOutput) { self.session.addOutput(self.videoOutput) }
                if let conn = self.videoOutput.connection(with: .video), conn.isVideoRotationAngleSupported(90) {
                    conn.videoRotationAngle = 90
                }
            } catch {
                DispatchQueue.main.async { self.unavailableReason = error.localizedDescription }
                self.session.commitConfiguration()
                return
            }
            self.session.commitConfiguration()
            self.session.startRunning()
            DispatchQueue.main.async {
                self.running = self.session.isRunning
                if !self.session.isRunning {
                    self.unavailableReason = "Camera did not start. On the simulator, pick a photo of a card."
                }
            }
        }
    }
}

extension CameraSession: AVCaptureVideoDataOutputSampleBufferDelegate {
    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        onFrame?(sampleBuffer)
    }
}
