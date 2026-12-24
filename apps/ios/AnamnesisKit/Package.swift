// swift-tools-version: 6.0
import PackageDescription

// Run ../scripts/build-core.sh first: it makes the XCFramework and the Swift bindings.
let package = Package(
    name: "AnamnesisKit",
    defaultLocalization: "en",
    platforms: [.iOS("18.4"), .macOS(.v15)],
    products: [
        .library(name: "AnamnesisKit", targets: ["AnamnesisKit", "AnamnesisCore", "AnamnesisGlance"]),
        // All that a widget extension may link: no Rust core and no Keychain.
        .library(name: "AnamnesisGlance", targets: ["AnamnesisGlance"]),
    ],
    targets: [
        .binaryTarget(name: "AnamnesisFFI", path: "Generated/AnamnesisFFI.xcframework"),
        // Bindings written by uniffi-bindgen, plus nothing else.
        .target(
            name: "AnamnesisCore",
            dependencies: ["AnamnesisFFI"],
            linkerSettings: [.linkedFramework("Security"), .linkedFramework("SystemConfiguration")]
        ),
        .target(name: "AnamnesisGlance"),
        .target(name: "AnamnesisKit", dependencies: ["AnamnesisCore", "AnamnesisGlance"]),
        // Invented data. The app compiles these files only in its Demo configuration.
        .target(name: "AnamnesisDemo", dependencies: ["AnamnesisKit", "AnamnesisCore", "AnamnesisGlance"]),
        .testTarget(name: "AnamnesisKitTests", dependencies: ["AnamnesisKit", "AnamnesisDemo", "AnamnesisCore", "AnamnesisGlance"]),
    ],
    swiftLanguageModes: [.v6]
)
