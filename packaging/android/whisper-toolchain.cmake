if(NOT DEFINED ENV{ANDROID_NDK_HOME} OR NOT DEFINED ENV{ANDROID_ABI})
    message(FATAL_ERROR "Android NDK and cargo-ndk ABI are required")
endif()
set(ANDROID_ABI "$ENV{ANDROID_ABI}")
set(ANDROID_PLATFORM "android-$ENV{CARGO_NDK_ANDROID_PLATFORM}")
include("$ENV{ANDROID_NDK_HOME}/build/cmake/android.toolchain.cmake")
# pthread_setaffinity_np for CTranslate2 (translation), see the header.
set(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS} -include ${CMAKE_CURRENT_LIST_DIR}/cxx-compat.h")
