// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "HostImDemoBindings",
    platforms: [.iOS(.v16)],
    products: [.library(name: "MpSdk", targets: ["MpSdk"])],
    dependencies: [.package(url: "https://github.com/airbnb/lottie-spm.git", exact: "4.3.4")],
    targets: [
        .binaryTarget(name: "MpSdkFFI", path: "Generated/MpSdk.xcframework"),
        .target(
            name: "MpSdk",
            dependencies: ["MpSdkFFI", .product(name: "Lottie", package: "lottie-spm")],
            path: "Generated/Bindings",
            exclude: ["NativeMedia/THIRD_PARTY_LIGHTCOMPRESSOR_IOS_LICENSE.md"],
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
