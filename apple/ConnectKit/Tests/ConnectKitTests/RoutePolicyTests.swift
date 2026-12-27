import ConnectCore
import XCTest

@testable import ConnectKit

#if os(iOS)
import AVFoundation
#endif

/// The route policy (plan Task 9): one case per port type, and the unplug that matters most.
final class RoutePolicyTests: XCTestCase {
    private func decide(_ outputs: [AudioPortKind], _ inputs: [AudioPortKind] = [.builtInMic]) -> RouteDecision {
        AudioRoutePolicy.decide(outputs: outputs, inputs: inputs)
    }

    func testBuiltInReceiverIsSpeakerWithVPIO() {
        XCTAssertEqual(decide([.builtInReceiver]), RouteDecision(route: .speaker, voiceProcessing: true, mode: .voiceChat))
    }

    func testBuiltInSpeakerIsSpeakerWithVPIO() {
        XCTAssertEqual(decide([.builtInSpeaker]), RouteDecision(route: .speaker, voiceProcessing: true, mode: .voiceChat))
    }

    func testHeadphonesAreHeadsetWithoutVPIO() {
        XCTAssertEqual(decide([.headphones]), RouteDecision(route: .headset, voiceProcessing: false, mode: .standard))
    }

    func testHeadsetMicIsHeadset() {
        XCTAssertEqual(decide([.headphones], [.headsetMic]), .headset)
        // An input-only route (no output reported yet) decides by its input.
        XCTAssertEqual(decide([], [.headsetMic]), .headset)
    }

    func testUSBAudioIsHeadset() {
        // Apple's USB-C to 3.5 mm adapter (plan decision 20) is USB audio.
        XCTAssertEqual(decide([.usbAudio], [.usbAudio]), .headset)
        XCTAssertEqual(decide([], [.usbAudio]), .headset)
    }

    func testLineOutIsHeadset() {
        XCTAssertEqual(decide([.lineOut]), .headset)
    }

    func testBluetoothHFPIsBluetoothWithoutVPIO() {
        XCTAssertEqual(decide([.bluetoothHFP], [.bluetoothHFP]), RouteDecision(route: .bluetooth, voiceProcessing: false, mode: .standard))
        XCTAssertEqual(decide([], [.bluetoothHFP]), .bluetooth)
    }

    func testBluetoothLEIsBluetooth() {
        XCTAssertEqual(decide([.bluetoothLE], [.bluetoothLE]), .bluetooth)
    }

    func testBluetoothA2DPIsBluetooth() {
        XCTAssertEqual(decide([.bluetoothA2DP]), .bluetooth)
    }

    func testBuiltInMicAloneIsSpeaker() {
        XCTAssertEqual(decide([], [.builtInMic]), .speaker)
        XCTAssertEqual(decide([], []), .speaker)
    }

    func testOtherOutputsKeepEchoCancellation() {
        // AirPlay, HDMI, car audio: an acoustic path the app cannot rule out.
        XCTAssertEqual(decide([.other]), .speaker)
        XCTAssertEqual(decide([.headphones, .other]), .speaker)
    }

    func testUSBMicWithSpeakerOutputKeepsVPIO() {
        // The output carries the echo path: a USB mic alone never turns echo cancellation off.
        XCTAssertEqual(decide([.builtInSpeaker], [.usbAudio]), .speaker)
    }

    func testUnpluggedHeadsetGoesToSpeakerWithVPIO() {
        let before = decide([.headphones], [.headsetMic])
        XCTAssertEqual(before.route, .headset)
        XCTAssertFalse(before.voiceProcessing)
        // After the unplug iOS reports the built-in speaker (category option .defaultToSpeaker).
        let after = decide([.builtInSpeaker], [.builtInMic])
        XCTAssertEqual(after.route, .speaker)
        XCTAssertTrue(after.voiceProcessing)
        XCTAssertEqual(after.mode, .voiceChat)
    }

    /// The core's jitter floor (Task 6): 10 ms only on `.headset` with wired Ethernet, raised to
    /// 20 ms live when the route leaves `.headset`. So only wired ports may decide `.headset`.
    func testOnlyWiredPortsDecideHeadset() {
        let wired: Set<AudioPortKind> = [.headphones, .headsetMic, .usbAudio, .lineOut]
        for p in AudioPortKind.allCases {
            let d = decide([p], [p])
            XCTAssertEqual(d.route == .headset, wired.contains(p), "\(p) -> \(d.route)")
            if d.route != .speaker {
                XCTAssertFalse(d.voiceProcessing, "\(p)")
            }
        }
    }

    #if os(iOS)
    func testAVAudioSessionPortsMap() {
        let cases: [(AVAudioSession.Port, AudioPortKind)] = [
            (.builtInReceiver, .builtInReceiver),
            (.builtInSpeaker, .builtInSpeaker),
            (.builtInMic, .builtInMic),
            (.headphones, .headphones),
            (.headsetMic, .headsetMic),
            (.usbAudio, .usbAudio),
            (.lineOut, .lineOut),
            (.bluetoothHFP, .bluetoothHFP),
            (.bluetoothLE, .bluetoothLE),
            (.bluetoothA2DP, .bluetoothA2DP),
            (.airPlay, .other),
            (.HDMI, .other),
            (.carAudio, .other),
            (.lineIn, .other),
        ]
        for (port, kind) in cases {
            XCTAssertEqual(AudioPortKind(port), kind, "\(port.rawValue)")
        }
        let wiredOut: [AVAudioSession.Port] = [.headphones]
        let wiredIn: [AVAudioSession.Port] = [.headsetMic]
        let speakerOut: [AVAudioSession.Port] = [.builtInSpeaker]
        let micIn: [AVAudioSession.Port] = [.builtInMic]
        XCTAssertEqual(AudioRoutePolicy.decide(outputs: wiredOut, inputs: wiredIn), .headset)
        XCTAssertEqual(AudioRoutePolicy.decide(outputs: speakerOut, inputs: micIn), .speaker)
        XCTAssertEqual(SessionMode.voiceChat.avMode, .voiceChat)
        XCTAssertEqual(SessionMode.standard.avMode, .default)
        XCTAssertTrue(AudioRoutePolicy.categoryOptions.contains(.defaultToSpeaker))
        XCTAssertEqual(AudioRoutePolicy.categoryOptions.rawValue & 0x4, 0x4)  // Bluetooth HFP
    }
    #endif
}
