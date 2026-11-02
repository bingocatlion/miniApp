#include "include/mp_sdk/mp_sdk_plugin.h"

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>
#include <sys/utsname.h>
#include <sys/statvfs.h>
#include <unistd.h>
#include <cstring>

#define MP_SDK_PLUGIN(obj) \
  (G_TYPE_CHECK_INSTANCE_CAST((obj), mp_sdk_plugin_get_type(), \
                               MpSdkPlugin))

struct _MpSdkPlugin {
  GObject parent_instance;
};

G_DEFINE_TYPE(MpSdkPlugin, mp_sdk_plugin, g_object_get_type())

// Called when a method call is received from Flutter.
static void mp_sdk_plugin_handle_method_call(
    MpSdkPlugin* self,
    FlMethodCall* method_call) {
  g_autoptr(FlMethodResponse) response = nullptr;

  const gchar* method = fl_method_call_get_name(method_call);

  if (strcmp(method, "getPlatformVersion") == 0) {
    struct utsname uname_data = {};
    uname(&uname_data);
    g_autofree gchar *version = g_strdup_printf("Linux %s", uname_data.release);
    g_autoptr(FlValue) result = fl_value_new_string(version);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (strcmp(method, "getSdkVersion") == 0) {
    g_autoptr(FlValue) result = fl_value_new_string("0.1.0");
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (strcmp(method, "isNativeLibraryLoaded") == 0) {
    g_autoptr(FlValue) result = fl_value_new_bool(TRUE);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (strcmp(method, "getPlatformInfo") == 0) {
    g_autoptr(FlValue) result = fl_value_new_map();
    
    // Platform information
    fl_value_set_string_take(result, "platform", fl_value_new_string("linux"));
    
    struct utsname uname_data = {};
    uname(&uname_data);
    fl_value_set_string_take(result, "version", fl_value_new_string(uname_data.release));
    fl_value_set_string_take(result, "machine", fl_value_new_string(uname_data.machine));
    fl_value_set_string_take(result, "nodename", fl_value_new_string(uname_data.nodename));
    
    fl_value_set_string_take(result, "isLibraryLoaded", fl_value_new_bool(TRUE));
    fl_value_set_string_take(result, "isFlutterEnvironment", fl_value_new_bool(TRUE));
    
    // System information
    long page_size = sysconf(_SC_PAGESIZE);
    long num_pages = sysconf(_SC_PHYS_PAGES);
    if (page_size > 0 && num_pages > 0) {
      fl_value_set_string_take(result, "totalMemory", fl_value_new_int(page_size * num_pages));
    }
    
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (strcmp(method, "getStoragePath") == 0) {
    const gchar* home_dir = g_get_home_dir();
    g_autofree gchar* storage_path = g_build_filename(home_dir, ".local", "share", "mp_sdk", NULL);
    
    // Create directory if it doesn't exist
    g_mkdir_with_parents(storage_path, 0755);
    
    g_autoptr(FlValue) result = fl_value_new_string(storage_path);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (strcmp(method, "getDeviceCapabilities") == 0) {
    g_autoptr(FlValue) result = fl_value_new_map();
    
    // Basic Linux capabilities
    fl_value_set_string_take(result, "hasFileSystem", fl_value_new_bool(TRUE));
    fl_value_set_string_take(result, "hasNetwork", fl_value_new_bool(TRUE));
    
    // Check for display
    const gchar* display = g_getenv("DISPLAY");
    fl_value_set_string_take(result, "hasDisplay", fl_value_new_bool(display != nullptr));
    
    // Storage information
    struct statvfs stat;
    if (statvfs(g_get_home_dir(), &stat) == 0) {
      unsigned long total_space = stat.f_blocks * stat.f_frsize;
      unsigned long free_space = stat.f_bavail * stat.f_frsize;
      
      fl_value_set_string_take(result, "totalStorage", fl_value_new_int(total_space));
      fl_value_set_string_take(result, "availableStorage", fl_value_new_int(free_space));
    }
    
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }

  fl_method_call_respond(method_call, response, nullptr);
}

static void mp_sdk_plugin_dispose(GObject* object) {
  G_OBJECT_CLASS(mp_sdk_plugin_parent_class)->dispose(object);
}

static void mp_sdk_plugin_class_init(MpSdkPluginClass* klass) {
  G_OBJECT_CLASS(klass)->dispose = mp_sdk_plugin_dispose;
}

static void mp_sdk_plugin_init(MpSdkPlugin* self) {}

static void method_call_cb(FlMethodChannel* channel, FlMethodCall* method_call,
                          gpointer user_data) {
  MpSdkPlugin* plugin = MP_SDK_PLUGIN(user_data);
  mp_sdk_plugin_handle_method_call(plugin, method_call);
}

void mp_sdk_plugin_register_with_registrar(FlPluginRegistrar* registrar) {
  MpSdkPlugin* plugin = MP_SDK_PLUGIN(
      g_object_new(mp_sdk_plugin_get_type(), nullptr));

  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) channel =
      fl_method_channel_new(fl_plugin_registrar_get_messenger(registrar),
                            "mp_sdk",
                            FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, method_call_cb,
                                            g_object_ref(plugin),
                                            g_object_unref);

  g_object_unref(plugin);
}