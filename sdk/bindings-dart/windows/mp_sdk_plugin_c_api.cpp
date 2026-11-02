#include "include/mp_sdk/mp_sdk_plugin_c_api.h"

#include <flutter/plugin_registrar_windows.h>

#include "mp_sdk_plugin.h"

void MpSdkPluginCApiRegisterWithRegistrar(
    FlutterDesktopPluginRegistrarRef registrar) {
  mp_sdk::MpSdkPlugin::RegisterWithRegistrar(
      flutter::PluginRegistrarManager::GetInstance()
          ->GetRegistrar<flutter::PluginRegistrarWindows>(registrar));
}