#if canImport(UIKit)
import UIKit

public final class MpAnimationPlayerView: UIImageView {
    public let playerController: MpAnimationPlayerController
    private let ownsController: Bool
    private var frameListenerToken: MpFrameListenerToken?

    public var onStatusChanged: ((String) -> Void)? {
        didSet {
            playerController.onStatusChanged = onStatusChanged
        }
    }

    public init(playerController: MpAnimationPlayerController) {
        self.playerController = playerController
        ownsController = false
        super.init(frame: .zero)
        configure()
    }

    public convenience init() {
        self.init(playerController: MpAnimationPlayerController(), ownsController: true)
    }

    private init(playerController: MpAnimationPlayerController, ownsController: Bool) {
        self.playerController = playerController
        self.ownsController = ownsController
        super.init(frame: .zero)
        configure()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        if ownsController {
            playerController.release()
        } else {
            playerController.setVisible(false)
        }
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        playerController.setVisible(window != nil && !isHidden && alpha > 0)
    }

    public override var isHidden: Bool {
        didSet {
            playerController.setVisible(window != nil && !isHidden && alpha > 0)
        }
    }

    public override var alpha: CGFloat {
        didSet {
            playerController.setVisible(window != nil && !isHidden && alpha > 0)
        }
    }

    public override var intrinsicContentSize: CGSize {
        .zero
    }

    @discardableResult
    public func load(data: Data, cacheKeyHint: String? = nil) throws -> MpAnimationMetadata {
        try playerController.load(data: data, cacheKeyHint: cacheKeyHint)
    }

    public func play() {
        playerController.play()
    }

    public func pause() {
        playerController.pause()
    }

    public func stop() {
        playerController.stop()
    }

    public func seek(frameIndex: UInt32) {
        playerController.seek(frameIndex: frameIndex)
    }

    public func setPlayerVisible(_ visible: Bool) {
        playerController.setVisible(visible)
    }

    public func clearFrameCache() {
        playerController.clearFrameCache()
    }

    private func configure() {
        contentMode = .scaleAspectFit
        clipsToBounds = true
        setContentHuggingPriority(.defaultLow, for: .horizontal)
        setContentHuggingPriority(.defaultLow, for: .vertical)
        setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        frameListenerToken = playerController.addFrameListener { [weak self] image, _ in
            let displayImage = MpAnimationFrameVisibility.ensureVisible(image)
            if Thread.isMainThread {
                self?.image = UIImage(cgImage: displayImage)
            } else {
                DispatchQueue.main.async {
                    self?.image = UIImage(cgImage: displayImage)
                }
            }
        }
    }
}
#endif
