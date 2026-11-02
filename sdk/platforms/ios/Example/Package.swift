// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "MpSdkExample",
    platforms: [
        .iOS(.v12),
        .macOS(.v10_15),
    ],
    products: [
        .executable(
            name: "MpSdkExample",
            targets: ["MpSdkExample"]
        ),
    ],
    dependencies: [
        .package(name: "ios", path: "../"),
    ],
    targets: [
        .executableTarget(
            name: "MpSdkExample",
            dependencies: [.product(name: "MpSdk", package: "ios")],
            path: "Sources"
        ),
    ]
)
