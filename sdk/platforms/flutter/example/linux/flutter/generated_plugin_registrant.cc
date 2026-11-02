//
//  Generated file. Do not edit.
//

// clang-format off

#include "generated_plugin_registrant.h"

#include <mp_sdk/uak_web_sdk_plugin.h>
#include <mp_sdk_flutter/uak_web_sdk_flutter_plugin.h>

void fl_register_plugins(FlPluginRegistry* registry) {
  g_autoptr(FlPluginRegistrar) mp_sdk_registrar =
      fl_plugin_registry_get_registrar_for_plugin(registry, "MpSdkPlugin");
  uak_web_sdk_plugin_register_with_registrar(mp_sdk_registrar);
  g_autoptr(FlPluginRegistrar) mp_sdk_flutter_registrar =
      fl_plugin_registry_get_registrar_for_plugin(registry, "MpSdkFlutterPlugin");
  uak_web_sdk_flutter_plugin_register_with_registrar(mp_sdk_flutter_registrar);
}
