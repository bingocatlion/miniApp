import Dimina
import SwiftUI
import UIKit
#if MP_HOST_BRIDGE_UI_TEST
import CryptoKit
import MpSdk
#endif

/// Gives the mini program a UIKit navigation stack while the host retains the SwiftUI tabs.
struct DiminaLaunchScreen: UIViewControllerRepresentable {
    /// Creates the presentation stack Dimina uses for its own pages.
    func makeUIViewController(context: Context) -> UINavigationController {
        UINavigationController(rootViewController: LocalLaunchController())
    }

    /// The launch controls own their state and need no updates from the parent tabs.
    func updateUIViewController(_ controller: UINavigationController, context: Context) {}
}

private final class LocalLaunchController: UIViewController {
    private static let appID = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"

    private let launchButton = UIButton(type: .system)
    private let statusLabel = UILabel()
    #if MP_HOST_BRIDGE_UI_TEST
    private var bridgeSdk: MpSdk?
    private var publishedLaunch: MpMiniProgramLaunch?
    private var fixture: PublishedLaunchFixture?
    private var catalog: BridgeCatalogProbe?
    #endif

    /// Presents the bundled sample action and reports install or launch errors in the host.
    override func viewDidLoad() {
        super.viewDidLoad()
        title = "本地小程序"
        view.backgroundColor = .systemGroupedBackground

        launchButton.setTitle("启动示例小程序", for: .normal)
        launchButton.accessibilityIdentifier = "host-launch-sample"
        launchButton.addTarget(self, action: #selector(launchSample), for: .touchUpInside)

        #if MP_HOST_BRIDGE_UI_TEST
        if PublishedLaunchFixture.isConfigured {
            launchButton.setTitle("启动发布示例", for: .normal)
        }
        #endif
        statusLabel.text = "等待启动"
        statusLabel.textColor = .secondaryLabel
        statusLabel.numberOfLines = 0

        let controls = UIStackView(arrangedSubviews: [launchButton, statusLabel])
        controls.axis = .vertical
        controls.alignment = .leading
        controls.spacing = 12
        controls.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(controls)
        NSLayoutConstraint.activate([
            controls.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 24),
            controls.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            controls.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
    }

    /// Releases the ticket when Dimina's capsule returns to the host controller.
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        #if MP_HOST_BRIDGE_UI_TEST
        guard let publishedLaunch else { return }
        self.publishedLaunch = nil
        do {
            try publishedLaunch.containerDidClose()
            let installed = DMPAppManager.sharedInstance().isExistsApp(appId: publishedLaunch.appId)
            statusLabel.text = installed ? "已撤销票据并保留安装包" : "已撤销票据"
            #if MP_HOST_BRIDGE_PERF_TEST
            if BridgePerformanceProbe.shared.enabled {
                statusLabel.accessibilityIdentifier = "host-bridge-performance-result"
                statusLabel.text = BridgePerformanceProbe.shared.report()
            }
            #endif
        } catch {
            statusLabel.text = "票据清理失败"
        }
        #endif
    }

    /// Prevents overlapping installation and launch operations from repeated taps.
    @objc private func launchSample() {
        launchButton.isEnabled = false
        Task {
            defer { launchButton.isEnabled = true }
            #if MP_HOST_BRIDGE_UI_TEST
            if PublishedLaunchFixture.isConfigured {
                await launchPublishedSample()
                return
            }
            #endif
            await installAndLaunchSample()
        }
    }

    /// Installs the packaged ZIP with DiminaKit and opens its compiled home page.
    private func installAndLaunchSample() async {
        guard let package = Bundle.main.url(forResource: "HostDemoMiniProgram", withExtension: "zip"),
              let navigationController else {
            statusLabel.text = "未找到本机示例包"
            return
        }

        let manager = DMPAppManager.sharedInstance()
        statusLabel.text = "正在安装示例小程序"
        do {
            _ = try await manager.installMiniProgram(appId: Self.appID, packagePath: package.path)
            let config = DMPAppConfig(appName: "宿主演示", appId: Self.appID)
            let app = manager.appWithConfig(appConfig: config)
            guard let navigator = app.getNavigator() else {
                statusLabel.text = "无法打开小程序页面"
                return
            }
            navigator.setup(navigationController: navigationController)
            await app.launch(launchConfig: DMPLaunchConfig())
            statusLabel.text = navigationController.topViewController === self ? "小程序启动失败" : "示例包已安装"
        } catch {
            statusLabel.text = "示例包安装失败"
        }
    }

    #if MP_HOST_BRIDGE_UI_TEST
    /// Uses the local publication fixture with the same native path a host integrates.
    private func launchPublishedSample() async {
        let manager = DMPAppManager.sharedInstance()
        statusLabel.text = "正在检查发布版本"
        do {
            guard let navigationController else { throw BridgeFixtureError.invalidOrigin }
            let current: PublishedLaunchFixture
            if let fixture {
                current = fixture
            } else {
                current = try await PublishedLaunchFixture.load()
                try await manager.uninstallMiniProgram(appId: current.appId)
                guard !manager.isExistsApp(appId: current.appId) else {
                    throw BridgeFixtureError.packageStillInstalled
                }
                fixture = current
            }
            catalog = try BridgeCatalogProbe.load()
            let sdk = try await fixtureSdk(current)
            catalog?.install()
            var query = current.trackStartup == true ? ["__mpStartup": "telemetry"] : [:]
            if ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_PERF"] == "1" {
                query["__mpBridgePerf"] = "hello"
            }
            if ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_STREAM"] == "1" {
                query["__mpBridgeStreamFixture"] = "1"
            }
            let launch = try await MpPlatform.startMiniProgram(
                sdk: sdk, appId: current.appAlias, appName: "宿主演示",
                navigationController: navigationController, query: query
            )
            publishedLaunch = launch
            if let catalog {
                try await catalog.start(sdk: sdk, launch: launch)
                if catalog.variant == .reduced {
                    publishedLaunch = nil
                    try await launch.close()
                    statusLabel.text = "MP_CATALOG_REDUCED:9012"
                }
            }
        } catch let refusal as MpLaunchRefused {
            let installed = fixture.map { manager.isExistsApp(appId: $0.appId) } == true
            let installation = installed ? "已保留安装包" : "已卸载安装包"
            statusLabel.text = "\(refusal.code) \(refusal.reason ?? "-") \(refusal.action ?? "-") \(installation)"
        } catch {
            if let catalog {
                let marker: String
                if case BridgeCatalogProbe.Failure.mismatch(let field) = error { marker = field }
                else { marker = String(describing: type(of: error)) }
                let message = "MP_CATALOG_FAIL:native-setup:\(marker)"
                if catalog.variant == .full, publishedLaunch != nil {
                    let alert = UIAlertController(title: "iOS bridge catalog", message: message, preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "继续", style: .default))
                    navigationController?.present(alert, animated: false)
                }
                statusLabel.text = message
            } else {
                statusLabel.text = "发布版本启动失败"
            }
        }
    }

    /// Creates one signed SDK session for every launch in the current test.
    private func fixtureSdk(_ fixture: PublishedLaunchFixture) async throws -> MpSdk {
        if let bridgeSdk { return bridgeSdk }
        let identity = Curve25519.Signing.PrivateKey()
        let signer = try HostImSigner(seed: Array(identity.rawRepresentation))
        let device = UUID().uuidString.lowercased()
        let root = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("DiminaBridge-" + device, isDirectory: true)
        let im = catalog?.variant == .full ? MpWire2Config(appRef: "mp_fixture", noisePrivateKey: Data(repeating: 24, count: 32)) : nil
        let config = MpConfig(
            hostKey: fixture.hostKey, hostSecret: fixture.hostSecret, baseUrl: fixture.origin,
            authIssuer: nil, storageRoot: root.path, deviceId: "f7-ios-" + device,
            platform: "ios", devicePublicKey: identity.publicKey.rawRepresentation,
            virtualFilePrefix: nil, im: im
        )
        let sdk = try await MpPlatform.initialize(config: config, signer: signer, consent: im == nil ? nil : BridgeCatalogConsent())
        bridgeSdk = sdk
        return sdk
    }
    #endif
}

#if MP_HOST_BRIDGE_UI_TEST
private struct PublishedLaunchFixture: Decodable {
    let origin: String
    let hostKey: String
    let hostSecret: String
    let appId: String
    let appAlias: String
    let trackStartup: Bool?

    /// The release scheme still uses fixture credentials only when XCTest supplies an address.
    static var isConfigured: Bool {
        let env = ProcessInfo.processInfo.environment
        return env["MP_HOST_PUBLISHED_FIXTURE"] != nil || env["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] != nil
    }

    /// Reads an isolated real host once, or uses the bundled synthetic bridge credentials.
    static func load() async throws -> PublishedLaunchFixture {
        let env = ProcessInfo.processInfo.environment
        if let endpoint = env["MP_HOST_PUBLISHED_FIXTURE"], let url = localURL(endpoint) {
            let (data, response) = try await URLSession.shared.data(for: URLRequest(
                url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10
            ))
            guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw BridgeFixtureError.invalidOrigin }
            let config = try JSONDecoder().decode(Self.self, from: data)
            guard let origin = localURL(config.origin), origin.port == url.port, origin.path.isEmpty else {
                throw BridgeFixtureError.invalidOrigin
            }
            return config
        }
        guard let origin = env["MP_HOST_BRIDGE_FIXTURE_ORIGIN"], localURL(origin) != nil else {
            throw BridgeFixtureError.invalidOrigin
        }
        return Self(origin: origin, hostKey: "hk_" + String(repeating: "A", count: 24),
                    hostSecret: String(repeating: "A", count: 43),
                    appId: "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ", appAlias: "demo_app", trackStartup: nil)
    }

    /// Fixture configuration and SDK traffic stay inside the simulator's loopback interface.
    private static func localURL(_ value: String) -> URL? {
        guard let url = URL(string: value), url.scheme == "http", url.host == "127.0.0.1", url.port != nil else {
            return nil
        }
        return url
    }
}

private enum BridgeFixtureError: Error {
    case invalidOrigin
    case packageStillInstalled
}
#endif
