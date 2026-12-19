# CMakeLists.txt for Owl SDK Linux plugin

cmake_minimum_required(VERSION 3.10)
set(PROJECT_NAME "mp_sdk")
project(${PROJECT_NAME} LANGUAGES CXX)

# This value is used when generating builds using this plugin, so it must
# not be changed
set(PLUGIN_NAME "mp_sdk_plugin")

# Define the plugin library target
add_library(${PLUGIN_NAME} SHARED
  "mp_sdk_plugin.cc"
)

# Apply a standard set of build settings that are configured in the
# application-level CMakeLists.txt. This can be removed for plugins that want
# full control over build settings.
apply_standard_settings(${PLUGIN_NAME})

# Symbols are hidden by default to reduce the plugin's public API surface.
set_target_properties(${PLUGIN_NAME} PROPERTIES
  CXX_VISIBILITY_PRESET hidden)
target_compile_definitions(${PLUGIN_NAME} PRIVATE FLUTTER_PLUGIN_IMPL)

# Source include directories and library dependencies. Add any plugin-specific
# dependencies here.
target_include_directories(${PLUGIN_NAME} INTERFACE
  "${CMAKE_CURRENT_SOURCE_DIR}/include")
target_link_libraries(${PLUGIN_NAME} PRIVATE flutter)
target_link_libraries(${PLUGIN_NAME} PRIVATE PkgConfig::GTK)

# Stage the matching platform library in Flutter's application lib directory.
set(PLATFORM_ARCH "x64")
if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
  set(PLATFORM_ARCH "arm64")
endif()
set(PLATFORM_DLL "${CMAKE_CURRENT_SOURCE_DIR}/../lib/native/linux-${PLATFORM_ARCH}/libmp_sdk_dart_platform.so")
set(BUNDLED_LIBRARIES "")
if(EXISTS "${PLATFORM_DLL}")
  get_filename_component(PLATFORM_DLL "${PLATFORM_DLL}" ABSOLUTE)
  list(APPEND BUNDLED_LIBRARIES "${PLATFORM_DLL}")
endif()
set(mp_sdk_bundled_libraries "${BUNDLED_LIBRARIES}" PARENT_SCOPE)
