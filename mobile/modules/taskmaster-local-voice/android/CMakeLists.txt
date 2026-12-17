cmake_minimum_required(VERSION 3.22)
project(taskmaster_opus LANGUAGES C CXX)
include(FetchContent)
FetchContent_Declare(opus
  URL https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz
  URL_HASH SHA256=6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(OPUS_INSTALL_PKG_CONFIG_MODULE OFF CACHE BOOL "")
set(OPUS_INSTALL_CMAKE_CONFIG_MODULE OFF CACHE BOOL "")
FetchContent_MakeAvailable(opus)
add_library(taskmaster_opus SHARED voice_jni.cpp)
target_link_libraries(taskmaster_opus PRIVATE opus)
target_link_options(taskmaster_opus PRIVATE "-Wl,-z,max-page-size=16384")
