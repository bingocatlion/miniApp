import Foundation
import QuartzCore

internal struct MpDisplayTick {
  let timestamp: CFTimeInterval
  let duration: CFTimeInterval
}

internal final class MpDisplayTicker {
  private let onTick: (MpDisplayTick) -> Void
  private var lastTimestamp: CFTimeInterval = 0

  #if os(iOS) || os(tvOS)
    private var displayLink: CADisplayLink?
  #else
    private var timer: DispatchSourceTimer?
  #endif

  init(onTick: @escaping (MpDisplayTick) -> Void) {
    self.onTick = onTick
  }

  deinit {
    invalidate()
  }

  func start() {
    #if os(iOS) || os(tvOS)
      guard displayLink == nil else { return }
      let link = CADisplayLink(target: self, selector: #selector(handleDisplayLink(_:)))
      link.add(to: .main, forMode: .common)
      displayLink = link
    #else
      guard timer == nil else { return }
      let source = DispatchSource.makeTimerSource(queue: .main)
      source.schedule(deadline: .now(), repeating: .milliseconds(16), leeway: .milliseconds(2))
      source.setEventHandler { [weak self] in
        self?.handleTimerTick()
      }
      timer = source
      source.resume()
    #endif
  }

  func invalidate() {
    #if os(iOS) || os(tvOS)
      displayLink?.invalidate()
      displayLink = nil
    #else
      timer?.cancel()
      timer = nil
    #endif
    lastTimestamp = 0
  }

  #if os(iOS) || os(tvOS)
    @objc private func handleDisplayLink(_ link: CADisplayLink) {
      onTick(MpDisplayTick(timestamp: link.timestamp, duration: link.duration))
    }
  #else
    private func handleTimerTick() {
      let now = CACurrentMediaTime()
      let duration = lastTimestamp == 0 ? 1.0 / 60.0 : max(1.0 / 120.0, now - lastTimestamp)
      lastTimestamp = now
      onTick(MpDisplayTick(timestamp: now, duration: duration))
    }
  #endif
}
