#
# To learn more about a Podspec see http://guides.cocoapods.org/syntax/podspec.html.
# Run `pod lib lint mp_sdk.podspec` to validate before publishing.
#
Pod::Spec.new do |s|
  s.name             = 'mp_sdk'
  s.version          = '0.1.0'
  s.summary          = 'Owl SDK for Flutter - Multi-platform SDK providing authentication, file management, and messaging capabilities'
  s.description      = <<-DESC
Owl SDK for Flutter applications providing:
- Authentication and token management
- File upload/download with progress tracking
- Real-time messaging capabilities
- Cross-platform support (iOS, Android, macOS, Windows, Linux)

This plugin uses FFI (Foreign Function Interface) to communicate with the native Rust SDK.
                       DESC
  s.homepage         = 'https://github.co/mp/sdk'
  s.license          = { :file => '../LICENSE' }
  s.author           = { 'Mp' => 'support@owl.example.com' }
  
  # Flutter plugin configuration
  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*'
  s.dependency 'FlutterMacOS'
  s.platform = :osx, '10.14'
  
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
  s.swift_version = '5.0'
  
  # FFI plugin configuration
  s.public_header_files = 'Classes/**/*.h'
  
  # Link against system frameworks
  s.frameworks = 'Foundation', 'AVFoundation', 'SystemConfiguration'
  
  platform_library = 'Libraries/libmp_sdk_dart_platform.dylib'
  if File.file?(File.join(__dir__, platform_library))
    s.vendored_libraries = platform_library
  end
end
