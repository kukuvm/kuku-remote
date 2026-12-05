cmake_minimum_required(VERSION 3.16)
project(kuku_ohos_ndk LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

add_library(kuku_ohos_ndk SHARED
    napi_init.cpp
    vdec_xcomponent.cpp
    screencapture_venc.cpp
    pc_input_injector.cpp
)

target_include_directories(kuku_ohos_ndk PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
)

target_compile_options(kuku_ohos_ndk PRIVATE
    -Wall
    -Wextra
    -Werror
    -fno-exceptions
    -fno-rtti
)

# Link ONLY `libace_napi.z.so` + `dl` at ELF DT_NEEDED level.
# All media (`libnative_media_vdec.so`, `libnative_media_venc.so`, `libnative_media_codecbase.so`),
# `XComponent` (`libace_ndk.z.so`), screen capture (`libnative_avscreencapture.so`), and HarmonyOS PC
# `2in1` input injection (`libohinput.so`) symbols are resolved via `dlopen`/`dlsym` at runtime so
# HarmonyOS NEXT phones/tablets (`API 12+`) never fail dynamic linking when PC-only APIs are absent.
target_link_libraries(kuku_ohos_ndk PUBLIC
    ace_napi.z
    ${CMAKE_DL_LIBS}
)
