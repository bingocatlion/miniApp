import Foundation
import SwiftUI
#if canImport(MpSdk)
import MpSdk
#endif

/// Presents issuer-approved permissions in the trusted host and completes the SDK callback once.
@MainActor
final class NativeConsentPresenter: ObservableObject, PlatformConsentUi {
    struct Request {
        let prompt: ConsentPrompt
        let completion: ConsentCallback
    }

    @Published private(set) var request: Request?

    /// Moves the foreign callback's display work onto the main actor.
    nonisolated func showConsent(prompt: ConsentPrompt, completion: ConsentCallback) {
        Task { @MainActor in
            guard self.request == nil else {
                completion.complete(decision: .deny)
                return
            }
            self.request = Request(prompt: prompt, completion: completion)
        }
    }

    /// Reports only the scopes the issuer displayed in this request.
    func finish(approved: Bool) {
        guard let request else { return }
        self.request = nil
        request.completion.complete(decision: approved ? .approve(grantedScopes: request.prompt.scopes.map(\.scope)) : .deny)
    }
}

/// Places the scope request above the host once the login sheet has dismissed.
struct NativeConsentOverlay: View {
    @ObservedObject var presenter: NativeConsentPresenter

    var body: some View {
        if let request = presenter.request {
            ZStack {
                Color.black.opacity(0.4).ignoresSafeArea()
                VStack(alignment: .leading, spacing: 12) {
                    Text(request.prompt.appName).font(.headline)
                    ForEach(request.prompt.scopes, id: \.scope) { scope in
                        Text(scope.title).font(.subheadline.bold())
                        Text(scope.description).font(.subheadline)
                    }
                    HStack {
                        Button("拒绝") { presenter.finish(approved: false) }
                            .accessibilityIdentifier("native-consent-deny")
                        Spacer()
                        Button("允许") { presenter.finish(approved: true) }
                            .accessibilityIdentifier("native-consent-approve")
                    }
                    .buttonStyle(.bordered)
                }
                .padding()
                .frame(maxWidth: 360)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                .padding()
                .accessibilityAddTraits(.isModal)
            }
            .onDisappear { presenter.finish(approved: false) }
        }
    }
}

/// Admits a native account through the trusted SwiftUI host and keeps one queue per SDK.
@MainActor
final class MpNativeAccountBinder {
    private let sdk: MpSdk
    private let binding = NativeAppBinding<AppSession>()

    /// Uses the already selected host SDK and its device identity.
    init(sdk: MpSdk) { self.sdk = sdk }

    /// Opens the login sheet only for 9011 and retries the exact original launch ticket.
    func bind(appID: String, ticket: String, show: @escaping @MainActor (NativeAccountPrompt?) -> Void) async throws -> AppSession {
        do {
            return try await binding.bind({ [sdk] in
                try await sdk.bindNativeApp(appId: appID, launchTicket: ticket)
            }, needsLogin: { error in
                guard case NativeAccountError.Platform(let code) = error else { return false }
                return code == 9011
            }, present: { [sdk] in
                await NativeAccountPrompt(sdk: sdk).present(show)
            }, signOut: { [sdk] in
                try await sdk.onHostLogout()
            })
        } catch NativeAppBinding<AppSession>.BindingError.cancelled {
            throw NativeAccountError.Platform(code: 9003)
        }
    }
}

/// Tracks uncommitted form state and allows an admitted authentication to settle after dismissal.
@MainActor
final class NativeAccountPrompt: ObservableObject, Identifiable {
    enum Mode: Hashable { case password, code, register }

    @Published private(set) var mode: Mode = .password
    @Published private(set) var busy = false
    @Published private(set) var notice: String?

    private let sdk: MpSdk
    private var response: CheckedContinuation<Bool, Never>?
    private var request: Task<Void, Never>?
    private var authenticated = false

    /// Presents one form for this SDK instance.
    init(sdk: MpSdk) { self.sdk = sdk }

    /// Dismisses immediately on cancellation and reports the eventual result of an in-flight submission.
    func present(_ show: @escaping @MainActor (NativeAccountPrompt?) -> Void) async -> NativeAppBinding<AppSession>.Decision {
        let proceed = await withTaskCancellationHandler {
            if Task.isCancelled { return false }
            return await withCheckedContinuation { continuation in
                response = continuation
                show(self)
            }
        } onCancel: {
            Task { @MainActor in self.cancel() }
        }
        show(nil)
        await request?.value
        return .init(continueBinding: proceed, authenticated: authenticated)
    }

    /// Cancels the current presentation once.
    func cancel() { finish(false) }

    /// Selects a different proof before the user starts another request.
    func select(_ mode: Mode) {
        guard !busy else { return }
        self.mode = mode
        notice = nil
    }

    /// Requests a verification code scoped to the current sign-in or registration flow.
    func sendCode(contact: String) {
        let contact = contact.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !contact.isEmpty else { return }
        let purpose: NativeOtpPurpose = mode == .register ? .register : .login
        perform {
            _ = try await self.sdk.requestNativeOtp(loginId: contact, purpose: purpose)
            if self.response != nil { self.notice = "验证码已发送。" }
        }
    }

    /// Submits exactly the proof required by the active flow.
    func submit(contact: String, password: String, code: String) {
        let contact = contact.trimmingCharacters(in: .whitespacesAndNewlines)
        let proof = mode
        guard !contact.isEmpty,
              proof == .code || !password.isEmpty,
              proof == .password || (code.utf8.count == 6 && code.utf8.allSatisfy({ (48...57).contains($0) })),
              proof != .register || password.utf8.count >= 8 else {
            notice = "请检查账号和凭据后重试。"
            return
        }
        perform {
            switch proof {
            case .password:
                _ = try await self.sdk.loginNativeAccount(loginId: contact, proof: .password(password: password))
            case .code:
                _ = try await self.sdk.loginNativeAccount(loginId: contact, proof: .otp(otp: code))
            case .register:
                let kind: NativeLoginIdKind = contact.hasPrefix("+") ? .phone : .email
                _ = try await self.sdk.registerNativeAccount(loginId: contact, kind: kind, password: password, otp: code)
            }
            self.authenticated = true
            self.finish(true)
        }
    }

    /// Clears the response slot before resuming its waiter.
    private func finish(_ proceed: Bool) {
        guard let continuation = response else { return }
        response = nil
        continuation.resume(returning: proceed)
    }

    /// Keeps the task available to the binder after the UI has disappeared.
    private func perform(_ operation: @escaping @MainActor () async throws -> Void) {
        guard response != nil, !busy else { return }
        notice = nil
        busy = true
        request = Task {
            defer { self.busy = false }
            do {
                try await operation()
            } catch {
                if self.response != nil { self.report(error) }
            }
        }
    }

    /// Displays catalog decisions without displaying any server error text.
    private func report(_ error: Error) {
        switch error {
        case NativeAccountError.Platform(1104):
            mode = .code
            notice = "需要使用验证码登录。"
        case NativeAccountError.Platform(1005): notice = "请求过于频繁，请稍后重试。"
        case NativeAccountError.Platform(1001), NativeAccountError.Platform(1100):
            notice = "请检查账号和凭据后重试。"
        default: notice = "暂时无法完成请求，请重试。"
        }
    }
}

/// Collects credentials only inside the host's SwiftUI sheet.
struct NativeAccountSheet: View {
    private enum Field: Hashable { case contact, password, code }

    @ObservedObject var prompt: NativeAccountPrompt
    @State private var contact = ""
    @State private var password = ""
    @State private var code = ""
    @FocusState private var focused: Field?

    /// Displays just the controls used by the selected proof.
    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("登录方式", selection: Binding(get: { prompt.mode }, set: { prompt.select($0) })) {
                        Text("密码").tag(NativeAccountPrompt.Mode.password)
                        Text("验证码").tag(NativeAccountPrompt.Mode.code)
                        Text("注册").tag(NativeAccountPrompt.Mode.register)
                    }
                    .pickerStyle(.segmented)
                    .accessibilityIdentifier("native-account-mode")
                    TextField("邮箱或手机号", text: $contact)
                        .textContentType(.username)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focused, equals: .contact)
                        .accessibilityIdentifier("native-account-contact")
                    if prompt.mode != .code {
                        SecureField("密码", text: $password)
                            .textContentType(.password)
                            .focused($focused, equals: .password)
                            .accessibilityIdentifier("native-account-password")
                    }
                    if prompt.mode != .password {
                        TextField("验证码", text: $code)
                            .keyboardType(.numberPad)
                            .textContentType(.oneTimeCode)
                            .focused($focused, equals: .code)
                            .accessibilityIdentifier("native-account-code")
                        Button("发送验证码") { prompt.sendCode(contact: contact) }
                            .disabled(contact.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            .accessibilityIdentifier("native-account-send-code")
                    }
                    Button(prompt.mode == .register ? "创建账户" : "登录") {
                        focused = nil
                        prompt.submit(contact: contact, password: password, code: code)
                    }
                    .accessibilityIdentifier("native-account-submit")
                }
                .disabled(prompt.busy)
                if let notice = prompt.notice {
                    Text(notice).accessibilityIdentifier("native-account-status")
                }
            }
            .navigationTitle("宿主登录")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") {
                        focused = nil
                        prompt.cancel()
                    }
                        .accessibilityIdentifier("native-account-cancel")
                }
            }
            .interactiveDismissDisabled()
            .onChange(of: prompt.mode) { _ in
                password = ""
                code = ""
            }
            .onDisappear {
                focused = nil
                contact = ""
                password = ""
                code = ""
                prompt.cancel()
            }
        }
    }
}
