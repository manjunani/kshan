// swift-tools-version:6.0
import PackageDescription

let package = Package(
    name: "Kshan",
    platforms: [.macOS(.v14)],
    targets: [
        // Rust core: static library + C headers, built by scripts/build-core.sh.
        .binaryTarget(name: "CamHubCoreFFI", path: "../build/CamHubCoreFFI.xcframework"),
        // UniFFI-generated Swift wrapper around the Rust core.
        .target(
            name: "CamHubCore",
            dependencies: ["CamHubCoreFFI"],
            path: "Sources/CamHubCore",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("NetFS"),
            ]
        ),
        .executableTarget(
            name: "Kshan",
            dependencies: ["CamHubCore"],
            path: "Sources/Kshan",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .linkedFramework("AVKit"),
                .linkedFramework("AVFoundation"),
            ]
        ),
    ]
)
