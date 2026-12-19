#if MP_HOST_BRIDGE_PERF_TEST
import Foundation

/// Test-only samples from the real worker handler and MainActor reply.
final class BridgePerformanceProbe: @unchecked Sendable {
    static let shared = BridgePerformanceProbe()
    let enabled = ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_PERF"] == "1"

    private let lock = NSLock()
    private var handler = Samples()
    private var reply = Samples()

    /// Starts the clock only for the BR-06 handshake.
    func begin(module: String, event: String) -> UInt64? {
        guard enabled, module == "MPAuth", event == "MPAuth.__hello" else { return nil }
        return DispatchTime.now().uptimeNanoseconds
    }

    /// Stops the clock before thread classification and synchronization.
    func finish(startedAt: UInt64, isReply: Bool = false) {
        let elapsed = DispatchTime.now().uptimeNanoseconds - startedAt
        let onMain = Thread.isMainThread
        lock.withLock {
            if isReply {
                reply.append(elapsed, onMain: onMain)
            } else {
                handler.append(elapsed, onMain: onMain)
            }
        }
    }

    /// Publishes nearest-rank figures after the worker has received its last callback.
    func report() -> String {
        lock.withLock {
            handler.report(prefix: "handler") + " " + reply.report(prefix: "reply")
        }
    }

    private struct Samples {
        private var seen = 0
        private var mainSamples = 0
        private var durations: [UInt64] = []

        /// Discards the first 32 observations and keeps the 1,000 timed samples.
        mutating func append(_ elapsed: UInt64, onMain: Bool) {
            guard seen < 1_032 else { return }
            seen += 1
            guard seen > 32 else { return }
            durations.append(elapsed)
            if onMain { mainSamples += 1 }
        }

        /// Formats only bounded aggregate timings and thread counts.
        func report(prefix: String) -> String {
            let sorted = durations.sorted()
            let count = sorted.count
            var report = "\(prefix)_samples=\(count) \(prefix)_main=\(mainSamples)"
            guard let maximum = sorted.last else { return report }
            let p50 = sorted[(count * 50 + 99) / 100 - 1]
            let p95 = sorted[(count * 95 + 99) / 100 - 1]
            let p99 = sorted[(count * 99 + 99) / 100 - 1]
            report += " \(prefix)_p50_ns=\(p50) \(prefix)_p95_ns=\(p95) \(prefix)_p99_ns=\(p99)"
            return report + " \(prefix)_max_ns=\(maximum)"
        }
    }
}
#endif
