#
# To learn more about a Podspec see http://guides.cocoapods.org/syntax/podspec.html.
# Run `pod lib lint mp_sdk_flutter.podspec` to validate before publishing.
#
Pod::Spec.new do |s|
  s.name             = 'mp_sdk_flutter'
  s.version          = '0.1.0'
  s.summary          = 'Flutter plugin for Owl SDK'
  s.description      = <<-DESC
A Flutter plugin that provides access to Owl SDK functionality including
authentication, file management, and messaging capabilities across multiple platforms.
                       DESC
  s.homepage         = 'https://github.co/mp/sdk'
  s.license          = { :type => 'MIT', :text => 'MIT License' }
  s.author           = { 'Mp' => 'support@owl.example.com' }
  s.source           = { :path => '.' }
  s.source_files = 'Classes/**/*'
  s.dependency 'Flutter'
  s.dependency 'mp_sdk'
  s.platform = :ios, '12.0'

  # Flutter.framework does not contain a i386 slice.
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES', 'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386' }
  s.swift_version = '5.0'
  
  # Native framework is provided by the mp_sdk pod dependency.
end
