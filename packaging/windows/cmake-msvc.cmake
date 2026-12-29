# CMake crates for x86_64-pc-windows-msvc (Visual Studio generator); wired in .cargo/config.toml.
# There cmake-rs replaces the Release flags with cc's own minus optimization: whisper.cpp, ggml,
# CTranslate2 and SentencePiece were built without /O. Put CMake's defaults back, keeping the rest.
foreach(lang C CXX)
  foreach(config RELEASE RELWITHDEBINFO)
    set(flags "${CMAKE_${lang}_FLAGS_${config}}")
    # Empty when nothing replaced them: CMake's own defaults apply.
    if(flags AND NOT flags MATCHES "/O2")
      set(CMAKE_${lang}_FLAGS_${config} "${flags} /O2 /Ob2 /DNDEBUG" CACHE STRING "" FORCE)
    endif()
  endforeach()
endforeach()
