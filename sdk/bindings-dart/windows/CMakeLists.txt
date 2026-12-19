# CMakeLists.txt for Owl SDK Windows plugin

cmake_minimum_required(VERSION 3.15)
set(PROJECT_NAME "mp_sdk")
project(${PROJECT_NAME} LANGUAGES CXX)

# This value is used when generating builds using this plugin, so it must
# not be changed
set(PLUGIN_NAME "mp_sdk_plugin")

# Any new source files that you add to the plugin should be added here.
list(APPEND PLUGIN_SOURCES
  "mp_sdk_plugin.cpp"
  "mp_sdk_plugin.h"
)

# Define the plugin library target. Its name must not be changed (see comment
# on PLUGIN_NAME above).
add_library(${PLUGIN_NAME} SHARED
  "include/mp_sdk/mp_sdk_plugin_c_api.h"
  "mp_sdk_plugin_c_api.cpp"
  ${PLUGIN_SOURCES}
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
target_link_libraries(${PLUGIN_NAME} PRIVATE flutter flutter_wrapper_plugin)

# Stage the shared native library alongside the application executable.
set(PLATFORM_DLL "${CMAKE_CURRENT_SOURCE_DIR}/../lib/native/windows-x64/mp_sdk_dart_platform.dll")
set(BUNDLED_LIBRARIES "")
if(EXISTS "${PLATFORM_DLL}")
  get_filename_component(PLATFORM_DLL "${PLATFORM_DLL}" ABSOLUTE)
  list(APPEND BUNDLED_LIBRARIES "${PLATFORM_DLL}")
endif()
set(mp_sdk_bundled_libraries "${BUNDLED_LIBRARIES}" PARENT_SCOPE)
