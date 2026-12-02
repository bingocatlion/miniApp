import Dimina
import SwiftUI
import UIKit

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

    /// Presents the bundled sample action and reports install or launch errors in the host.
    override func viewDidLoad() {
        super.viewDidLoad()
        title = "本地小程序"
        view.backgroundColor = .systemGroupedBackground

        launchButton.setTitle("启动示例小程序", for: .normal)
        launchButton.accessibilityIdentifier = "host-launch-sample"
        launchButton.addTarget(self, action: #selector(launchSample), for: .touchUpInside)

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

    /// Prevents overlapping installation and launch operations from repeated taps.
    @objc private func launchSample() {
        launchButton.isEnabled = false
        Task { await installAndLaunchSample() }
    }

    /// Installs the packaged ZIP with DiminaKit and opens its compiled home page.
    private func installAndLaunchSample() async {
        defer { launchButton.isEnabled = true }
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
}
