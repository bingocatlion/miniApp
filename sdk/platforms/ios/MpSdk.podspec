Pod::Spec.new do |spec|
  spec.name          = "MpSdk"
  spec.version       = "0.1.0"
  spec.summary       = "Owl SDK for iOS - Multi-platform SDK for authentication, file management, and messaging"
  spec.description   = <<-DESC
    Owl SDK provides a comprehensive solution for iOS applications requiring:
    
    • Authentication: User login, logout, and token management with secure credential storage
    • File Operations: Upload, download, and manage files with progress tracking and resumable transfers
    • Messaging: Real-time messaging with WebSocket connectivity and connection state management
    • Cross-platform: Supports iOS 12.0+, macOS 10.15+, watchOS 6.0+, and tvOS 12.0+
    
    Built with Rust core for performance and safety, with native Swift bindings for iOS integration.
  DESC

  spec.homepage      = "https://github.co/mp/sdk"
  spec.license       = { :type => "MIT", :text => "MIT License" }
  spec.author        = { "Mp Team" => "team@owl.example.com" }
  spec.source        = { :git => "https://github.co/mp/sdk.git", :tag => "#{spec.version}" }
  spec.social_media_url = "https://twitter.co/mp"
  spec.documentation_url = "https://docs.owl.example.com/sdk/ios"

  # Platform support
  spec.ios.deployment_target = "12.0"
  spec.osx.deployment_target = "10.15"
  spec.watchos.deployment_target = "6.0"
  spec.tvos.deployment_target = "12.0"
  spec.ios.dependency "lottie-ios", "4.3.4"
  spec.osx.dependency "lottie-ios", "4.3.4"
  spec.tvos.dependency "lottie-ios", "4.3.4"

  spec.swift_version = "5.9"
  spec.requires_arc = true

  # Source files and resources
  spec.source_files = "Sources/MpSdk/**/*.{swift,h}"
  spec.public_header_files = "Sources/MpSdk/MpSdkFFI.h"
  
  # XCFramework configuration
  spec.vendored_frameworks = "MpSdk.xcframework"
  spec.preserve_paths = "MpSdk.xcframework/**/*"

  # System frameworks
  spec.frameworks = "Foundation", "Security", "Network", "AudioToolbox", "VideoToolbox", "CoreMedia", "CoreVideo", "CoreFoundation", "AVFoundation"
  spec.ios.frameworks = "UIKit", "SystemConfiguration"
  spec.osx.frameworks = "AppKit", "SystemConfiguration"
  spec.watchos.frameworks = "WatchKit"
  spec.tvos.frameworks = "TVUIKit"
  spec.libraries = "z", "bz2", "c++", "iconv"

  # Weak frameworks for optional features
  spec.ios.weak_frameworks = "CryptoKit", "Combine"
  spec.osx.weak_frameworks = "CryptoKit", "Combine"

  # Build configuration
  spec.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386',
    'VALID_ARCHS[sdk=iphonesimulator*]' => 'x86_64 arm64',
    'VALID_ARCHS[sdk=iphoneos*]' => 'arm64',
    'ENABLE_BITCODE' => 'NO',
    'OTHER_LDFLAGS' => '-lc++ -lz -lbz2 -liconv',
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++17',
    'CLANG_CXX_LIBRARY' => 'libc++'
  }

  spec.user_target_xcconfig = {
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386',
    'ENABLE_BITCODE' => 'NO'
  }

  # Metadata
  spec.cocoapods_version = '>= 1.10.0'
  spec.static_framework = true
end
