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
    private var preparedFixture = false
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
        if ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] != nil {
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
            if let origin = ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] {
                await launchPublishedSample(origin: origin)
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
    private func launchPublishedSample(origin: String) async {
        let manager = DMPAppManager.sharedInstance()
        statusLabel.text = "正在检查发布版本"
        do {
            guard let url = URL(string: origin), url.scheme == "http", url.host == "127.0.0.1",
                  let navigationController else {
                throw BridgeFixtureError.invalidOrigin
            }
            if !preparedFixture {
                try await manager.uninstallMiniProgram(appId: Self.appID)
                guard !manager.isExistsApp(appId: Self.appID) else { throw BridgeFixtureError.packageStillInstalled }
                preparedFixture = true
            }
            let sdk = try await fixtureSdk(origin: origin)
            publishedLaunch = try await MpPlatform.startMiniProgram(
                sdk: sdk, appId: "demo_app", appName: "宿主演示", navigationController: navigationController
            )
        } catch let refusal as MpLaunchRefused {
            let installation = manager.isExistsApp(appId: Self.appID) ? "已保留安装包" : "已卸载安装包"
            statusLabel.text = "\(refusal.code) \(refusal.reason ?? "-") \(refusal.action ?? "-") \(installation)"
        } catch {
            statusLabel.text = "发布版本启动失败"
        }
    }

    /// Creates one SDK so repeated checks exercise the canonical alias mapping.
    private func fixtureSdk(origin: String) async throws -> MpSdk {
        if let bridgeSdk { return bridgeSdk }
        let identity = Curve25519.Signing.PrivateKey()
        let signer = try HostImSigner(seed: Array(identity.rawRepresentation))
        let root = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("DiminaBridge-" + UUID().uuidString, isDirectory: true)
        let config = MpConfig(
            hostKey: "hk_" + String(repeating: "A", count: 24),
            hostSecret: String(repeating: "A", count: 43), baseUrl: origin,
            authIssuer: nil, storageRoot: root.path, deviceId: "f7-ios-bridge",
            platform: "ios", devicePublicKey: identity.publicKey.rawRepresentation,
            virtualFilePrefix: nil, im: nil
        )
        let sdk = try await MpPlatform.initialize(config: config, signer: signer)
        bridgeSdk = sdk
        return sdk
    }
    #endif
}

#if MP_HOST_BRIDGE_UI_TEST
private enum BridgeFixtureError: Error {
    case invalidOrigin
    case packageStillInstalled
}
#endif
