cmake_minimum_required(VERSION 3.18)
project(mp_harmony_dimina LANGUAGES C CXX)

# Keep the shared library at the same output location as the vendor build.
if(NOT DEFINED CMAKE_LIBRARY_OUTPUT_DIRECTORY)
    set(CMAKE_LIBRARY_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}")
endif()
add_subdirectory("${CMAKE_CURRENT_LIST_DIR}/.." "${CMAKE_CURRENT_BINARY_DIR}/vendor")

# Dimina 1.8.0 applies the ARM flag to its container and the WAMR subdirectory.
# The OHOS toolchain already selects the correct architecture for x86_64.
if(OHOS_ARCH STREQUAL "x86_64")
    foreach(target IN ITEMS dimina dimina_wamr)
        get_target_property(options ${target} COMPILE_OPTIONS)
        list(REMOVE_ITEM options -march=armv8-a)
        set_property(TARGET ${target} PROPERTY COMPILE_OPTIONS "${options}")
    endforeach()

    # The x86_64 OHOS sysroot exposes MAP_32BIT in asm/mman.h for WAMR's POSIX mapper.
    get_target_property(wamr_source dimina_wamr SOURCE_DIR)
    set_property(SOURCE "${wamr_source}/upstream/core/shared/platform/common/posix/posix_memmap.c"
        TARGET_DIRECTORY dimina_wamr APPEND PROPERTY COMPILE_OPTIONS -include asm/mman.h)
endif()
