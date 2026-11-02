#ifndef FLUTTER_PLUGIN_MP_SDK_PLUGIN_H_
#define FLUTTER_PLUGIN_MP_SDK_PLUGIN_H_

#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>

#include <memory>

namespace mp_sdk {

class MpSdkPlugin : public flutter::Plugin {
 public:
  static void RegisterWithRegistrar(flutter::PluginRegistrarWindows *registrar);

  MpSdkPlugin();

  virtual ~MpSdkPlugin();

  // Disallow copy and assign.
  MpSdkPlugin(const MpSdkPlugin&) = delete;
  MpSdkPlugin& operator=(const MpSdkPlugin&) = delete;

 private:
  // Called when a method is called on this plugin's channel from Dart.
  void HandleMethodCall(
      const flutter::MethodCall<flutter::EncodableValue> &method_call,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result);
      
  // Helper methods for platform-specific functionality
  std::string GetPlatformVersion();
  std::string GetSdkVersion();
  bool IsNativeLibraryLoaded();
  flutter::EncodableMap GetPlatformInfo();
  std::string GetStoragePath();
  flutter::EncodableMap CheckPermissions();
  flutter::EncodableMap GetDeviceCapabilities();
  
  // System information helpers
  flutter::EncodableMap GetSystemInfo();
  flutter::EncodableMap GetHardwareInfo();
  flutter::EncodableMap GetStorageInfo();
  bool HasNetworkAccess();
};

}  // namespace mp_sdk

#endif  // FLUTTER_PLUGIN_MP_SDK_PLUGIN_H_