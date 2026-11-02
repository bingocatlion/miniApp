import Foundation

public final class MpFrameListenerToken {
    private let onCancel: () -> Void
    private var cancelled = false

    init(onCancel: @escaping () -> Void) {
        self.onCancel = onCancel
    }

    deinit {
        cancel()
    }

    public func cancel() {
        guard !cancelled else { return }
        cancelled = true
        onCancel()
    }
}
