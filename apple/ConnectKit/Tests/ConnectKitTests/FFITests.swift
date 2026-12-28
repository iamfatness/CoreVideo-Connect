#if os(macOS)
import AudioToolbox
import ConnectAudioC
import ConnectCore
import Foundation
import XCTest

@testable import ConnectKit

/// The Swift FFI end to end against `core-testnode` (an in-process node and a loopback guest
/// endpoint; `cargo build -p connect-core --example core-testnode` first, or set
/// `CONNECT_TESTNODE` to its path).
final class FFITests: XCTestCase {
    @MainActor
    func testJoinsTestNodeAndPressesKey() async throws {
        let node = try await TestNode.start()
        defer { node.stop() }

        let store = PanelStore()
        let client = ConnectClient(origin: node.origin, listener: store)
        let device = SoftDevice(port: client.audioPort())
        defer { device.stop() }

        client.joinGuest(code: node.code, name: "Swift", rejoin: nil)
        try await until(15, "Live", store) {
            if case .live = store.state { return true }
            return false
        }
        try await until(3, "2 strips", store) { store.panel?.strips.count == 2 }

        client.input(e: .press(channel: 1))
        try await until(3, "strip 1 held", store) {
            store.panel?.strips.first(where: { $0.channel == 1 })?.talk == .held
        }

        client.leave()
        try await until(5, "Stopped(left)", store) { store.state == .stopped(reason: .left) }
    }

    /// The render callback writes the core's output straight into an interleaved stereo buffer.
    @MainActor
    func testRenderProcFillsInterleavedStereo() throws {
        let client = ConnectClient(origin: "https://connect.corevideo.io", listener: PanelStore())
        let port = client.audioPort()
        let audio = OpaquePointer(bitPattern: UInt(port.raw()))
        let ctx = try XCTUnwrap(cc_io_context_create(nil, audio))
        defer { cc_io_context_destroy(ctx) }

        let frames: UInt32 = 240
        var samples = [Float](repeating: .nan, count: Int(frames) * 2)
        var flags = AudioUnitRenderActionFlags()
        var ts = AudioTimeStamp()
        ts.mFlags = .hostTimeValid
        ts.mHostTime = mach_absolute_time()
        let st = samples.withUnsafeMutableBytes { raw -> OSStatus in
            var abl = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(
                    mNumberChannels: 2, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
            return cc_render_proc(ctx, &flags, &ts, 0, frames, &abl)
        }
        XCTAssertEqual(st, noErr)
        // Nothing is playing: every sample was written (silence), none left as NaN.
        XCTAssertTrue(samples.allSatisfy { $0 == 0 })
        XCTAssertEqual(cc_io_context_render_count(ctx), 1)
        withExtendedLifetime(port) {}
    }

    /// The mono render callback (Voice-Processing IO fallback) folds the core's stereo into a mono
    /// buffer: every sample written (silence here), render counted.
    @MainActor
    func testMonoRenderProcFillsMonoBuffer() throws {
        let client = ConnectClient(origin: "https://connect.corevideo.io", listener: PanelStore())
        let port = client.audioPort()
        let ctx = try XCTUnwrap(cc_io_context_create(nil, OpaquePointer(bitPattern: UInt(port.raw()))))
        defer { cc_io_context_destroy(ctx) }
        XCTAssertEqual(cc_io_install_callbacks_mono(ctx), OSStatus(kAudio_ParamError))

        let frames: UInt32 = 480
        var mono = [Float](repeating: .nan, count: Int(frames))
        var flags = AudioUnitRenderActionFlags()
        var ts = AudioTimeStamp()
        ts.mFlags = .hostTimeValid
        ts.mHostTime = mach_absolute_time()
        let st = mono.withUnsafeMutableBytes { raw -> OSStatus in
            var abl = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(mNumberChannels: 1, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
            return cc_render_mono_proc(ctx, &flags, &ts, 0, frames, &abl)
        }
        XCTAssertEqual(st, noErr)
        XCTAssertTrue(mono.allSatisfy { $0 == 0 })
        XCTAssertEqual(cc_io_context_render_count(ctx), 1)
        withExtendedLifetime(port) {}
    }

    /// The context's counters: render callbacks counted (any buffer layout), the input peak reads 0
    /// with no capture, and a context without a unit refuses to install callbacks.
    @MainActor
    func testContextCountersAndInstall() throws {
        let client = ConnectClient(origin: "https://connect.corevideo.io", listener: PanelStore())
        let port = client.audioPort()
        let ctx = try XCTUnwrap(cc_io_context_create(nil, OpaquePointer(bitPattern: UInt(port.raw()))))
        defer { cc_io_context_destroy(ctx) }

        XCTAssertEqual(cc_io_context_render_count(ctx), 0)
        XCTAssertEqual(cc_io_context_take_input_peak(ctx), 0)
        XCTAssertEqual(cc_io_install_callbacks(ctx), OSStatus(kAudio_ParamError))

        var flags = AudioUnitRenderActionFlags()
        var ts = AudioTimeStamp()
        var mono = [Float](repeating: 0, count: 64)
        let st = mono.withUnsafeMutableBytes { raw -> OSStatus in
            // One mono buffer: not the stereo layout, so silence and a counted fault.
            var abl = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(mNumberChannels: 1, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
            return cc_render_proc(ctx, &flags, &ts, 0, 64, &abl)
        }
        XCTAssertEqual(st, noErr)
        XCTAssertEqual(cc_io_context_render_count(ctx), 1)
        XCTAssertEqual(cc_io_context_render_count(nil), 0)
        XCTAssertEqual(cc_io_context_take_input_peak(nil), 0)
        withExtendedLifetime(port) {}
    }
}

/// Polls `cond` on the main actor until it holds or `seconds` pass.
@MainActor
private func until(
    _ seconds: Double, _ what: String, _ store: PanelStore, _ cond: () -> Bool
) async throws {
    let deadline = Date().addingTimeInterval(seconds)
    while !cond() {
        if Date() > deadline {
            XCTFail("no \(what) within \(seconds) s; state \(store.state), panel \(String(describing: store.panel))")
            throw CancellationError()
        }
        try await Task.sleep(nanoseconds: 10_000_000)
    }
}

/// `core-testnode` as a child process; it exits when its stdin closes.
private final class TestNode {
    let origin: String
    let code: String
    private let process: Process
    private let stdin: Pipe

    private init(origin: String, code: String, process: Process, stdin: Pipe) {
        self.origin = origin
        self.code = code
        self.process = process
        self.stdin = stdin
    }

    static func start() async throws -> TestNode {
        let path: String
        if let p = ProcessInfo.processInfo.environment["CONNECT_TESTNODE"] {
            path = p
        } else {
            // apple/ConnectKit/Tests/ConnectKitTests/FFITests.swift -> repo root
            var root = URL(fileURLWithPath: #filePath)
            for _ in 0..<5 { root.deleteLastPathComponent() }
            path = root.appendingPathComponent("target/debug/examples/core-testnode").path
        }
        guard FileManager.default.isExecutableFile(atPath: path) else {
            XCTFail("core-testnode not built at \(path): cargo build -p connect-core --example core-testnode")
            throw CocoaError(.fileNoSuchFile)
        }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: path)
        let out = Pipe()
        let input = Pipe()
        p.standardOutput = out
        p.standardInput = input
        try p.run()

        struct Hello: Decodable { let origin: String; let code: String }
        var first: String?
        for try await line in out.fileHandleForReading.bytes.lines {
            first = line
            break
        }
        guard let line = first, let hello = try? JSONDecoder().decode(Hello.self, from: Data(line.utf8))
        else {
            p.terminate()
            XCTFail("core-testnode printed no {origin, code} line")
            throw CocoaError(.fileReadCorruptFile)
        }
        return TestNode(origin: hello.origin, code: hello.code, process: p, stdin: input)
    }

    func stop() {
        try? stdin.fileHandleForWriting.close()
        if process.isRunning {
            process.terminate()
        }
        process.waitUntilExit()
    }
}

/// A software device on the port's C ABI: 240-frame cycles (5 ms), mic silence, host times from the
/// mach clock in ns (as a real device's AudioTimeStamp gives).
private final class SoftDevice: @unchecked Sendable {
    private let port: AudioPort
    private let stopped = NSCondition()
    private var stopping = false
    private var done = false

    init(port: AudioPort) {
        self.port = port
        let t = Thread { [self] in run() }
        t.name = "test-dev"
        t.start()
    }

    private func run() {
        let audio = OpaquePointer(bitPattern: UInt(port.raw()))
        let mic = [Float](repeating: 0, count: 240)
        var out = [Float](repeating: 0, count: 480)
        var next = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        while true {
            stopped.lock()
            let stop = stopping
            stopped.unlock()
            if stop { break }
            mic.withUnsafeBufferPointer { cc_audio_capture(audio, $0.baseAddress, 240, next) }
            out.withUnsafeMutableBufferPointer { cc_audio_render(audio, $0.baseAddress, 240, next) }
            next += 5_000_000
            let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
            if next > now {
                usleep(useconds_t((next - now) / 1000))
            }
        }
        stopped.lock()
        done = true
        stopped.broadcast()
        stopped.unlock()
    }

    func stop() {
        stopped.lock()
        stopping = true
        while !done { stopped.wait() }
        stopped.unlock()
    }
}
#endif
