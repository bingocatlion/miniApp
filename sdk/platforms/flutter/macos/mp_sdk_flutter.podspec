Pod::Spec.new do |s|
  s.name             = 'mp_sdk_flutter'
  s.version          = '0.1.0'
  s.summary          = 'Flutter plugin for Owl SDK'
  s.description      = <<-DESC
A Flutter plugin that provides access to Owl SDK functionality.
                       DESC
  s.homepage         = 'https://github.co/mp/sdk'
  s.license          = { :type => 'MIT', :text => 'MIT License' }
  s.author           = { 'Mp' => 'support@owl.example.com' }
  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*'

  s.dependency 'FlutterMacOS'
  s.dependency 'mp_sdk'

  s.platform = :osx, '10.14'
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
  s.swift_version = '5.0'
end
