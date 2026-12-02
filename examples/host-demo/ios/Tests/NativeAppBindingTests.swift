import Foundation

@main
struct NativeAppBindingTests {
    enum PlatformError: Error { case needsLogin, invalidTicket, cancelled }

    /// Exercises the exact application admission and one retry after authentication.
    @MainActor static func main() async throws {
        var attempts = 0
        var prompts = 0
        let session = try await NativeAppBinding<Int>().bind({
            attempts += 1
            if attempts == 1 { throw PlatformError.needsLogin }
            return 42
        }, needsLogin: { $0 as? PlatformError == .needsLogin }, present: {
            prompts += 1
            return .init(continueBinding: true, authenticated: true)
        }, signOut: {
            preconditionFailure("success keeps the authenticated session")
        })
        precondition(session == 42 && attempts == 2 && prompts == 1)
        try await invalidTicketNeverPrompts()
        try await dismissingACompletedRequestRevokesIt()
        try await cancellationKeepsTheQueueBehindRollback()
        print("Swift native binding checks passed (4)")
    }

    /// Preserves invalid admission without displaying any account prompt.
    @MainActor private static func invalidTicketNeverPrompts() async throws {
        do {
            _ = try await NativeAppBinding<Int>().bind({ throw PlatformError.invalidTicket },
                needsLogin: { $0 as? PlatformError == .needsLogin },
                present: { preconditionFailure("invalid ticket opens a prompt") },
                signOut: { preconditionFailure("invalid ticket signs out the host") })
            preconditionFailure("invalid ticket was accepted")
        } catch PlatformError.invalidTicket { }
    }

    /// Waits for a late accepted authentication and retires it before the caller can retry.
    @MainActor private static func dismissingACompletedRequestRevokesIt() async throws {
        let binding = NativeAppBinding<Int>()
        var logouts = 0
        do {
            _ = try await binding.bind({ throw PlatformError.needsLogin },
                needsLogin: { $0 as? PlatformError == .needsLogin },
                present: { .init(continueBinding: false, authenticated: true) },
                signOut: { logouts += 1 })
            preconditionFailure("dismissal was accepted")
        } catch NativeAppBinding<Int>.BindingError.cancelled { }
        precondition(logouts == 1)
    }

    /// Allows a queued binding to start only after the cancelled sign-in is revoked.
    @MainActor private static func cancellationKeepsTheQueueBehindRollback() async throws {
        let binding = NativeAppBinding<Int>()
        var finishAuthentication: CheckedContinuation<Void, Never>?
        var finishLogout: CheckedContinuation<Void, Never>?
        var calls = [String]()
        let first = Task {
            try await binding.bind({
                calls.append("first")
                throw PlatformError.needsLogin
            }, needsLogin: { $0 as? PlatformError == .needsLogin }, present: {
                await withCheckedContinuation { finishAuthentication = $0 }
                return .init(continueBinding: true, authenticated: true)
            }, signOut: {
                calls.append("logout")
                await withCheckedContinuation { finishLogout = $0 }
            })
        }
        while finishAuthentication == nil { await Task.yield() }
        first.cancel()
        let second = Task {
            try await binding.bind({
                calls.append("second")
                return 2
            },
                needsLogin: { _ in false }, present: { preconditionFailure("second binding needs no sign-in") },
                signOut: { preconditionFailure("second binding stays active") })
        }
        finishAuthentication?.resume()
        while finishLogout == nil { await Task.yield() }
        precondition(calls == ["first", "logout"])
        finishLogout?.resume()
        do {
            _ = try await first.value
            preconditionFailure("cancelled binding returned a session")
        } catch is CancellationError { }
        let result = try await second.value
        precondition(result == 2 && calls == ["first", "logout", "second"])
    }
}
