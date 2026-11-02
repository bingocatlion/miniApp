// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "MpSdk",
    platforms: [
        .iOS(.v12),
        .macOS(.v10_15),
        .watchOS(.v6),
        .tvOS(.v12),
    ],
    products: [
        .library(
            name: "MpSdk",
            targets: ["MpSdk"]
        ),
    ],
    targets: [
        .binaryTarget(
            name: "MpSdkFFI",
            path: "MpSdk.xcframework"
        ),
        .target(
            name: "MpSdk",
            dependencies: ["MpSdkFFI"],
            path: "Sources/MpSdk",
            linkerSettings: [
                .linkedFramework("AudioToolbox"),
                .linkedFramework("VideoToolbox"),
                .linkedFramework("CoreMedia"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("AVFoundation"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedLibrary("z"),
                .linkedLibrary("bz2.1.0", .when(platforms: [.macOS])),
                .linkedLibrary("bz2", .when(platforms: [.iOS, .watchOS, .tvOS])),
                .linkedLibrary("c++"),
                .linkedLibrary("iconv"),
            ]
        ),
        .testTarget(
            name: "MpSdkTests",
            dependencies: ["MpSdk"],
            path: "Tests/MpSdkTests"
        ),
    ]
)
