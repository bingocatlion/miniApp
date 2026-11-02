#include "mp_sdk_plugin.h"

// This must be included before many other Windows headers.
#include <windows.h>

// For getPlatformVersion; remove unless needed for your plugin implementation.
#include <VersionHelpers.h>
#include <wininet.h>
#include <psapi.h>
#include <shlobj.h>
#include <comdef.h>
#include <wbemidl.h>

#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>
#include <flutter/standard_method_codec.h>

#include <memory>
#include <sstream>
#include <string>

#pragma comment(lib, "wininet.lib")
#pragma comment(lib, "psapi.lib")
#pragma comment(lib, "shell32.lib")
#pragma comment(lib, "wbemuuid.lib")

namespace mp_sdk {

// static
void MpSdkPlugin::RegisterWithRegistrar(
    flutter::PluginRegistrarWindows *registrar) {
  auto channel =
      std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
          registrar->messenger(), "mp_sdk",
          &flutter::StandardMethodCodec::GetInstance());

  auto plugin = std::make_unique<MpSdkPlugin>();

  channel->SetMethodCallHandler(
      [plugin_pointer = plugin.get()](const auto &call, auto result) {
        plugin_pointer->HandleMethodCall(call, std::move(result));
      });

  registrar->AddPlugin(std::move(plugin));
}

MpSdkPlugin::MpSdkPlugin() {}

MpSdkPlugin::~MpSdkPlugin() {}

void MpSdkPlugin::HandleMethodCall(
    const flutter::MethodCall<flutter::EncodableValue> &method_call,
    std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
  
  const std::string& method_name = method_call.method_name();
  
  if (method_name.compare("getPlatformVersion") == 0) {
    std::string version = GetPlatformVersion();
    result->Success(flutter::EncodableValue(version));
  } else if (method_name.compare("getSdkVersion") == 0) {
    std::string version = GetSdkVersion();
    result->Success(flutter::EncodableValue(version));
  } else if (method_name.compare("isNativeLibraryLoaded") == 0) {
    bool isLoaded = IsNativeLibraryLoaded();
    result->Success(flutter::EncodableValue(isLoaded));
  } else if (method_name.compare("getPlatformInfo") == 0) {
    flutter::EncodableMap info = GetPlatformInfo();
    result->Success(flutter::EncodableValue(info));
  } else if (method_name.compare("getStoragePath") == 0) {
    std::string path = GetStoragePath();
    result->Success(flutter::EncodableValue(path));
  } else if (method_name.compare("checkPermissions") == 0) {
    flutter::EncodableMap permissions = CheckPermissions();
    result->Success(flutter::EncodableValue(permissions));
  } else if (method_name.compare("getDeviceCapabilities") == 0) {
    flutter::EncodableMap capabilities = GetDeviceCapabilities();
    result->Success(flutter::EncodableValue(capabilities));
  } else {
    result->NotImplemented();
  }
}

std::string MpSdkPlugin::GetPlatformVersion() {
  std::ostringstream version_stream;
  version_stream << "Windows ";
  
  if (IsWindows10OrGreater()) {
    version_stream << "10+";
  } else if (IsWindows8Point1OrGreater()) {
    version_stream << "8.1";
  } else if (IsWindows8OrGreater()) {
    version_stream << "8";
  } else if (IsWindows7OrGreater()) {
    version_stream << "7";
  } else {
    version_stream << "Unknown";
  }
  
  return version_stream.str();
}

std::string MpSdkPlugin::GetSdkVersion() {
  return "0.1.0";
}

bool MpSdkPlugin::IsNativeLibraryLoaded() {
  // The actual library loading is handled by the Dart FFI layer
  // This is just for Windows-specific validation
  return true;
}

flutter::EncodableMap MpSdkPlugin::GetPlatformInfo() {
  flutter::EncodableMap info;
  
  info[flutter::EncodableValue("platform")] = flutter::EncodableValue("windows");
  info[flutter::EncodableValue("version")] = flutter::EncodableValue(GetPlatformVersion());
  info[flutter::EncodableValue("isLibraryLoaded")] = flutter::EncodableValue(IsNativeLibraryLoaded());
  info[flutter::EncodableValue("isFlutterEnvironment")] = flutter::EncodableValue(true);
  
  // Add system information
  flutter::EncodableMap systemInfo = GetSystemInfo();
  for (const auto& pair : systemInfo) {
    info[pair.first] = pair.second;
  }
  
  // Add hardware information
  flutter::EncodableMap hardwareInfo = GetHardwareInfo();
  for (const auto& pair : hardwareInfo) {
    info[pair.first] = pair.second;
  }
  
  return info;
}

std::string MpSdkPlugin::GetStoragePath() {
  PWSTR path = nullptr;
  HRESULT hr = SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr, &path);
  
  if (SUCCEEDED(hr)) {
    std::wstring wpath(path);
    CoTaskMemFree(path);
    
    // Convert to UTF-8
    int size = WideCharToMultiByte(CP_UTF8, 0, wpath.c_str(), -1, nullptr, 0, nullptr, nullptr);
    std::string utf8Path(size - 1, 0);
    WideCharToMultiByte(CP_UTF8, 0, wpath.c_str(), -1, &utf8Path[0], size, nullptr, nullptr);
    
    // Append SDK directory
    utf8Path += "\\MpSdk";
    
    // Create directory if it doesn't exist
    std::wstring wSdkPath(utf8Path.begin(), utf8Path.end());
    CreateDirectoryW(wSdkPath.c_str(), nullptr);
    
    return utf8Path;
  }
  
  // Fallback to temp directory
  wchar_t tempPath[MAX_PATH];
  GetTempPathW(MAX_PATH, tempPath);
  
  int size = WideCharToMultiByte(CP_UTF8, 0, tempPath, -1, nullptr, 0, nullptr, nullptr);
  std::string utf8TempPath(size - 1, 0);
  WideCharToMultiByte(CP_UTF8, 0, tempPath, -1, &utf8TempPath[0], size, nullptr, nullptr);
  
  return utf8TempPath;
}

flutter::EncodableMap MpSdkPlugin::CheckPermissions() {
  flutter::EncodableMap permissions;
  
  // Network access (generally available on Windows)
  permissions[flutter::EncodableValue("internet")] = flutter::EncodableValue(HasNetworkAccess());
  permissions[flutter::EncodableValue("networkState")] = flutter::EncodableValue(true);
  
  // File system access (within user directories)
  permissions[flutter::EncodableValue("fileAccess")] = flutter::EncodableValue(true);
  
  // Windows doesn't have the same permission model as mobile platforms
  permissions[flutter::EncodableValue("camera")] = flutter::EncodableValue(true);
  permissions[flutter::EncodableValue("microphone")] = flutter::EncodableValue(true);
  
  return permissions;
}

flutter::EncodableMap MpSdkPlugin::GetDeviceCapabilities() {
  flutter::EncodableMap capabilities;
  
  // Basic Windows capabilities
  capabilities[flutter::EncodableValue("hasFileSystem")] = flutter::EncodableValue(true);
  capabilities[flutter::EncodableValue("hasNetwork")] = flutter::EncodableValue(HasNetworkAccess());
  capabilities[flutter::EncodableValue("hasDisplay")] = flutter::EncodableValue(true);
  capabilities[flutter::EncodableValue("supportsNotifications")] = flutter::EncodableValue(true);
  
  // Storage information
  flutter::EncodableMap storageInfo = GetStorageInfo();
  for (const auto& pair : storageInfo) {
    capabilities[pair.first] = pair.second;
  }
  
  // System information
  SYSTEM_INFO sysInfo;
  GetSystemInfo(&sysInfo);
  capabilities[flutter::EncodableValue("processorCount")] = flutter::EncodableValue(static_cast<int32_t>(sysInfo.dwNumberOfProcessors));
  
  // Memory information
  MEMORYSTATUSEX memInfo;
  memInfo.dwLength = sizeof(MEMORYSTATUSEX);
  if (GlobalMemoryStatusEx(&memInfo)) {
    capabilities[flutter::EncodableValue("totalMemory")] = flutter::EncodableValue(static_cast<int64_t>(memInfo.ullTotalPhys));
    capabilities[flutter::EncodableValue("availableMemory")] = flutter::EncodableValue(static_cast<int64_t>(memInfo.ullAvailPhys));
  }
  
  return capabilities;
}

flutter::EncodableMap MpSdkPlugin::GetSystemInfo() {
  flutter::EncodableMap info;
  
  // Get Windows version information
  OSVERSIONINFOEXW osvi = {};
  osvi.dwOSVersionInfoSize = sizeof(osvi);
  
  // Note: GetVersionEx is deprecated, but still works for basic info
  if (GetVersionExW(reinterpret_cast<OSVERSIONINFOW*>(&osvi))) {
    info[flutter::EncodableValue("majorVersion")] = flutter::EncodableValue(static_cast<int32_t>(osvi.dwMajorVersion));
    info[flutter::EncodableValue("minorVersion")] = flutter::EncodableValue(static_cast<int32_t>(osvi.dwMinorVersion));
    info[flutter::EncodableValue("buildNumber")] = flutter::EncodableValue(static_cast<int32_t>(osvi.dwBuildNumber));
  }
  
  // Get computer name
  wchar_t computerName[MAX_COMPUTERNAME_LENGTH + 1];
  DWORD size = sizeof(computerName) / sizeof(computerName[0]);
  if (GetComputerNameW(computerName, &size)) {
    int utf8Size = WideCharToMultiByte(CP_UTF8, 0, computerName, -1, nullptr, 0, nullptr, nullptr);
    std::string utf8Name(utf8Size - 1, 0);
    WideCharToMultiByte(CP_UTF8, 0, computerName, -1, &utf8Name[0], utf8Size, nullptr, nullptr);
    info[flutter::EncodableValue("computerName")] = flutter::EncodableValue(utf8Name);
  }
  
  return info;
}

flutter::EncodableMap MpSdkPlugin::GetHardwareInfo() {
  flutter::EncodableMap info;
  
  SYSTEM_INFO sysInfo;
  GetSystemInfo(&sysInfo);
  
  // Processor architecture
  std::string architecture;
  switch (sysInfo.wProcessorArchitecture) {
    case PROCESSOR_ARCHITECTURE_AMD64:
      architecture = "x64";
      break;
    case PROCESSOR_ARCHITECTURE_ARM:
      architecture = "ARM";
      break;
    case PROCESSOR_ARCHITECTURE_ARM64:
      architecture = "ARM64";
      break;
    case PROCESSOR_ARCHITECTURE_INTEL:
      architecture = "x86";
      break;
    default:
      architecture = "Unknown";
      break;
  }
  
  info[flutter::EncodableValue("processorArchitecture")] = flutter::EncodableValue(architecture);
  info[flutter::EncodableValue("processorCount")] = flutter::EncodableValue(static_cast<int32_t>(sysInfo.dwNumberOfProcessors));
  info[flutter::EncodableValue("pageSize")] = flutter::EncodableValue(static_cast<int32_t>(sysInfo.dwPageSize));
  
  return info;
}

flutter::EncodableMap MpSdkPlugin::GetStorageInfo() {
  flutter::EncodableMap info;
  
  // Get storage information for the system drive
  ULARGE_INTEGER freeBytesAvailable, totalNumberOfBytes, totalNumberOfFreeBytes;
  
  if (GetDiskFreeSpaceExW(L"C:\\", &freeBytesAvailable, &totalNumberOfBytes, &totalNumberOfFreeBytes)) {
    info[flutter::EncodableValue("totalStorage")] = flutter::EncodableValue(static_cast<int64_t>(totalNumberOfBytes.QuadPart));
    info[flutter::EncodableValue("availableStorage")] = flutter::EncodableValue(static_cast<int64_t>(freeBytesAvailable.QuadPart));
  }
  
  return info;
}

bool MpSdkPlugin::HasNetworkAccess() {
  DWORD flags;
  return InternetGetConnectedState(&flags, 0) != 0;
}

}  // namespace mp_sdk