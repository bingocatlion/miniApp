// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "HostImDemoBindings",
    platforms: [.iOS(.v16)],
    products: [.library(name: "MpSdk", targets: ["MpSdk"])],
    targets: [
        .binaryTarget(name: "MpSdkFFI", path: "Generated/MpSdk.xcframework"),
        .target(
            name: "MpSdk",
            dependencies: ["MpSdkFFI"],
            path: "Generated/Bindings",
            linkerSettings: [
                .linkedFramework("CoreFoundation"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("Network"),
                .linkedLibrary("z"),
                .linkedLibrary("bz2"),
                .linkedLibrary("iconv"),
                .linkedLibrary("resolv"),
                .linkedLibrary("c++"),
            ]
        ),
    ]
)
