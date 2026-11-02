// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "MpSdkiOSApp",
    platforms: [
        .iOS(.v15),
    ],
    products: [
        .executable(
            name: "MpSdkiOSApp",
            targets: ["MpSdkiOSApp"]
        ),
    ],
    dependencies: [
        .package(name: "ios", path: "../../"),
    ],
    targets: [
        .executableTarget(
            name: "MpSdkiOSApp",
            dependencies: [.product(name: "MpSdk", package: "ios")],
            path: "Sources",
            resources: [
                .process("Resources"),
            ]
        ),
    ]
)
