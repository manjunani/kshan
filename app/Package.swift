// swift-tools-version:6.0
import PackageDescription

let package = Package(
    name: "Kshan",
    platforms: [.macOS(.v14)],
    dependencies: [
        // Automatic updates (docs/updates.md). Pinned to an exact release; bump on purpose only.
        .package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.11.0"),
    ],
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
            dependencies: [
                "CamHubCore",
                .product(name: "Sparkle", package: "Sparkle"),
            ],
            path: "Sources/Kshan",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .linkedFramework("AVKit"),
                .linkedFramework("AVFoundation"),
            ]
        ),
    ]
)
