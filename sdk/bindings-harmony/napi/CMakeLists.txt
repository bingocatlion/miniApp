# libmp_sdk_napi.so (OHOS) and the host C++ tests of the NAPI core.
#
# OHOS (per ABI, see scripts/build-ohos.sh):
#   cmake -S napi -B <build> -G Ninja -DCMAKE_TOOLCHAIN_FILE=$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake \
#         -DOHOS_ARCH=arm64-v8a|x86_64 -DMP_RUST_LIB=<target>/release/libmp_sdk_harmony.a
# Host tests (see scripts/test-host.sh):
#   cmake -S napi -B <build> -DMP_NAPI_HOST_TESTS=ON -DMP_RUST_LIB=<host target>/debug/libmp_sdk_harmony.a [-DMP_ASAN=ON]
cmake_minimum_required(VERSION 3.16)
project(mp_sdk_napi CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

option(MP_NAPI_HOST_TESTS "Build the host unit tests instead of the OHOS module" OFF)
option(MP_ASAN "Build with AddressSanitizer" OFF)
set(MP_RUST_LIB "" CACHE FILEPATH "Path to libmp_sdk_harmony.a for the target being built")

set(MP_INCLUDE ${CMAKE_CURRENT_SOURCE_DIR}/../include)

if(OHOS)
  # ohos.toolchain.cmake passes --gcc-toolchain, which clang reports as unused under -Werror.
  add_compile_options(-Wno-unused-command-line-argument)
endif()

set(MP_ASAN_RUNTIME "" CACHE FILEPATH "Optional ASan runtime dylib to link instead of the compiler's own")

if(MP_ASAN)
  add_compile_options(-fsanitize=address -fno-omit-frame-pointer -g)
  if(MP_ASAN_RUNTIME)
    # Apple clang 17's ASan runtime hangs during shadow-memory init on this macOS (dyld header walk);
    # link the newer compiler-rt runtime shipped with the Rust toolchain instead.
    add_compile_options(-mllvm -asan-guard-against-version-mismatch=0)
    get_filename_component(MP_ASAN_RUNTIME_DIR ${MP_ASAN_RUNTIME} DIRECTORY)
    add_link_options(-fsanitize=address -fno-sanitize-link-runtime ${MP_ASAN_RUNTIME}
                     -Wl,-rpath,${MP_ASAN_RUNTIME_DIR})
  else()
    add_link_options(-fsanitize=address)
  endif()
endif()

add_library(mp_napi_core STATIC core/mp_napi_core.cpp)
target_include_directories(mp_napi_core PUBLIC ${CMAKE_CURRENT_SOURCE_DIR} ${MP_INCLUDE})
target_compile_options(mp_napi_core PRIVATE -Wall -Wextra -Werror)

if(MP_NAPI_HOST_TESTS)
  find_package(Threads REQUIRED)
  add_executable(mp_napi_core_test tests/test_main.cpp tests/core_test.cpp)
  target_link_libraries(mp_napi_core_test PRIVATE mp_napi_core Threads::Threads)
  target_compile_options(mp_napi_core_test PRIVATE -Wall -Wextra)

  if(MP_RUST_LIB)
    add_executable(mp_napi_integration_test tests/test_main.cpp tests/integration_test.cpp c_abi_real.cpp)
    target_link_libraries(mp_napi_integration_test PRIVATE mp_napi_core ${MP_RUST_LIB} Threads::Threads)
    if(APPLE)
      target_link_libraries(mp_napi_integration_test PRIVATE "-framework CoreFoundation" "-framework Security" "-framework SystemConfiguration")
    else()
      target_link_libraries(mp_napi_integration_test PRIVATE dl m)
    endif()
  endif()
else()
  if(NOT MP_RUST_LIB)
    message(FATAL_ERROR "MP_RUST_LIB (libmp_sdk_harmony.a for ${OHOS_ARCH}) is required")
  endif()
  add_library(mp_sdk_napi SHARED mp_sdk_napi.cpp c_abi_real.cpp)
  target_compile_options(mp_sdk_napi PRIVATE -Wall -Wextra -Werror -fvisibility=hidden)
  # Only the module constructor needs to be visible; Rust symbols stay internal to the .so.
  target_link_libraries(mp_sdk_napi PRIVATE mp_napi_core ${MP_RUST_LIB} ace_napi.z hilog_ndk.z dl m)
  target_link_options(mp_sdk_napi PRIVATE -Wl,--gc-sections -Wl,--exclude-libs,ALL -Wl,-z,defs)
endif()
