import Foundation

/// Queues the requests that can change one trusted host's authenticated account.
@MainActor
final class NativeAppBinding<Session> {
    /// Separates the user's intent from the result of an in-flight authentication.
    struct Decision {
        let continueBinding: Bool
        let authenticated: Bool
    }

    enum BindingError: Error { case cancelled }

    private var tail: Task<Void, Never>?

    /// Binds the original ticket once authentication completes.
    func bind(
        _ attempt: @escaping @MainActor () async throws -> Session,
        needsLogin: @escaping @MainActor (Error) -> Bool,
        present: @escaping @MainActor () async -> Decision,
        signOut: @escaping @MainActor () async throws -> Void
    ) async throws -> Session {
        let preceding = tail
        let binding = Task { @MainActor in
            await preceding?.value
            var authenticated = false
            do {
                try Task.checkCancellation()
                let session: Session
                do {
                    session = try await attempt()
                } catch where needsLogin(error) {
                    try Task.checkCancellation()
                    let decision = await present()
                    authenticated = decision.authenticated
                    guard decision.continueBinding else { throw BindingError.cancelled }
                    try Task.checkCancellation()
                    session = try await attempt()
                }
                try Task.checkCancellation()
                return session
            } catch {
                if authenticated && (Task.isCancelled || error is BindingError) {
                    // A new task lets rollback finish even when the calling view was cancelled.
                    try await Task { try await signOut() }.value
                }
                throw error
            }
        }
        tail = Task { _ = await binding.result }
        return try await withTaskCancellationHandler {
            try await binding.value
        } onCancel: {
            binding.cancel()
        }
    }
}
