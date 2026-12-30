// swift-tools-version: 6.0
import PackageDescription

// Run ../scripts/build-core.sh first: it makes the XCFramework and the Swift bindings.
let package = Package(
    name: "AnamnesisKit",
    defaultLocalization: "en",
    platforms: [.iOS("18.4"), .macOS(.v15)],
    products: [
        .library(name: "AnamnesisKit", targets: ["AnamnesisKit", "AnamnesisCore", "AnamnesisShared", "AnamnesisGlance"]),
        // For the notification extension: the record without any screens.
        .library(name: "AnamnesisShared", targets: ["AnamnesisShared", "AnamnesisCore"]),
        // All that a widget extension may link: no Rust core and no Keychain.
        .library(name: "AnamnesisGlance", targets: ["AnamnesisGlance"]),
    ],
    targets: [
        .binaryTarget(name: "HealthFFI", path: "Generated/HealthFFI.xcframework"),
        // Bindings written by uniffi-bindgen, plus nothing else.
        .target(
            name: "AnamnesisCore",
            dependencies: ["HealthFFI"],
            linkerSettings: [.linkedFramework("Security"), .linkedFramework("SystemConfiguration")]
        ),
        .target(name: "AnamnesisShared", dependencies: ["AnamnesisCore"]),
        .target(name: "AnamnesisGlance"),
        .target(name: "AnamnesisKit", dependencies: ["AnamnesisCore", "AnamnesisShared", "AnamnesisGlance"]),
        // Invented data. The app compiles these files only in its Demo configuration.
        .target(name: "AnamnesisDemo", dependencies: ["AnamnesisKit", "AnamnesisCore", "AnamnesisShared"]),
        .testTarget(name: "AnamnesisKitTests", dependencies: ["AnamnesisKit", "AnamnesisDemo", "AnamnesisCore", "AnamnesisShared", "AnamnesisGlance"]),
    ],
    swiftLanguageModes: [.v6]
)
