# CMake crates (whisper.cpp, CTranslate2, SentencePiece) cross-compiling for iOS; wired in .cargo/config.toml.
# cmake-rs passes compiler flags (--target, -isysroot) but no system name once a toolchain file is set.
set(CMAKE_SYSTEM_NAME iOS)
set(CMAKE_SYSTEM_PROCESSOR arm64)
set(CMAKE_MACOSX_BUNDLE OFF)
# SentencePiece's CMakeLists calls this helper (from ios-cmake) on its command line tools; a no-op is enough.
function(set_xcode_property)
endfunction()
