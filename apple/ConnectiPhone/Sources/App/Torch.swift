import AVFoundation
import os

/// The tally torch (spec 7: "optional torch flash on program"). `AppModel` decides when it is lit
/// (`TorchPolicy`: program, switched on in Settings, foreground only); this drives the LED.
@MainActor
protocol TorchControl: AnyObject {
    /// The device has a torch (the Settings switch shows only then).
    var available: Bool { get }
    func flash(on: Bool)
}

/// The back camera's torch through `AVCaptureDevice` only: no capture session is made, so the camera
/// is never opened and no camera permission is asked. A refused or failed change is logged and
/// tried again on the next one.
@MainActor
final class Torch: TorchControl {
    private let log = Logger(subsystem: "io.corevideo.connect", category: "torch")
    private var lit = false

    private var device: AVCaptureDevice? {
        AVCaptureDevice.default(for: .video)
    }

    var available: Bool {
        device?.hasTorch == true
    }

    func flash(on: Bool) {
        guard let d = device, d.hasTorch else {
            lit = false
            return
        }
        if on == lit && (d.torchMode == .on) == on { return }
        do {
            try d.lockForConfiguration()
            defer { d.unlockForConfiguration() }
            if on {
                guard d.isTorchAvailable, d.isTorchModeSupported(.on) else {
                    log.error("torch not available now (thermal or in use)")
                    lit = false
                    return
                }
                try d.setTorchModeOn(level: AVCaptureDevice.maxAvailableTorchLevel)
            } else {
                d.torchMode = .off
            }
            lit = on
        } catch {
            log.error("torch \(on ? "on" : "off", privacy: .public) failed: \(error.localizedDescription, privacy: .public)")
            lit = false
        }
    }
}
