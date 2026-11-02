//
//  Generated file. Do not edit.
//

// clang-format off

#include "generated_plugin_registrant.h"

#include <mp_sdk/uak_web_sdk_plugin.h>
#include <mp_sdk_flutter/uak_web_sdk_flutter_plugin.h>

void RegisterPlugins(flutter::PluginRegistry* registry) {
  MpSdkPluginRegisterWithRegistrar(
      registry->GetRegistrarForPlugin("MpSdkPlugin"));
  MpSdkFlutterPluginRegisterWithRegistrar(
      registry->GetRegistrarForPlugin("MpSdkFlutterPlugin"));
}
