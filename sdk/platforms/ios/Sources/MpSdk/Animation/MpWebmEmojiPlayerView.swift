#if canImport(UIKit)
import UIKit

public final class MpWebmEmojiPlayerView: UIImageView {
    public let playerController: MpWebmEmojiPlayerController
    private let ownsController: Bool
    private var frameListenerToken: MpFrameListenerToken?

    public var onStatusChanged: ((String) -> Void)? {
        didSet {
            playerController.onStatusChanged = onStatusChanged
        }
    }

    public init() {
        self.playerController = MpWebmEmojiPlayerController()
        ownsController = true
        super.init(frame: .zero)
        configure()
    }

    public init(playerController: MpWebmEmojiPlayerController) {
        self.playerController = playerController
        ownsController = false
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
    public func loadFrameSequence(manifestJson: String, autoplay: Bool = false) throws -> MpWebmEmojiFrameSequence {
        try playerController.loadFrameSequence(manifestJson: manifestJson, autoplay: autoplay)
    }

    @discardableResult
    public func loadFromFileManager(
        _ fileManager: FileManager,
        fileId: String,
        maxFrames: UInt32 = 120,
        fallbackFrameIntervalMs: UInt32 = 33,
        autoplay: Bool = false
    ) async throws -> MpWebmEmojiFrameSequence {
        try await playerController.loadFromFileManager(
            fileManager,
            fileId: fileId,
            maxFrames: maxFrames,
            fallbackFrameIntervalMs: fallbackFrameIntervalMs,
            autoplay: autoplay
        )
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

    public func setPlayerVisible(_ visible: Bool) {
        playerController.setVisible(visible)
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
