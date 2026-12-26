// swift-tools-version:5.10
//
// ConnectKit: the Swift side of connect-core for the iPhone app (phase 2) and the Mac app (phase 3).
// Run apple/scripts/build-core.sh first: it builds and stages Frameworks/ConnectCoreFFI.xcframework
// and Sources/ConnectCore/connect_core.swift (both git-ignored).

import PackageDescription

let package = Package(
    name: "ConnectKit",
    platforms: [.iOS("17.4"), .macOS(.v14)],
    products: [
        .library(name: "ConnectKit", targets: ["ConnectKit"]),
        .library(name: "ConnectCore", targets: ["ConnectCore"]),
        .library(name: "ConnectAudioC", targets: ["ConnectAudioC"]),
    ],
    targets: [
        // connect-core's static library and UniFFI header (module `connect_coreFFI`).
        .binaryTarget(name: "ConnectCoreFFI", path: "Frameworks/ConnectCoreFFI.xcframework"),
        // The generated UniFFI bindings: ConnectClient, ClientListener, PanelSnapshot, ...
        .target(
            name: "ConnectCore",
            dependencies: ["ConnectCoreFFI"],
            path: "Sources/ConnectCore",
            // The Rust static library's system dependencies (rustls-platform-verifier uses the
            // Security framework; std links libiconv on Apple targets).
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("iconv"),
            ]
        ),
        // The audio IO callbacks (C, real-time safe) on the four-function `cc_audio_*` ABI.
        .target(
            name: "ConnectAudioC",
            dependencies: ["ConnectCoreFFI"],
            linkerSettings: [.linkedFramework("AudioToolbox")]
        ),
        .target(name: "ConnectKit", dependencies: ["ConnectCore", "ConnectAudioC"]),
        .testTarget(
            name: "ConnectKitTests",
            dependencies: ["ConnectKit", "ConnectCore", "ConnectAudioC"]
        ),
    ]
)
