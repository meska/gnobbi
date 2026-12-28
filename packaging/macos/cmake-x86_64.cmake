# CMake crates for x86_64-apple-darwin; wired in .cargo/config.toml.
# ct2rs-sys asks for arm64 whenever the *host* is arm64, also when the target is Intel.
set(CMAKE_SYSTEM_NAME Darwin)
set(CMAKE_SYSTEM_PROCESSOR x86_64)
set(CMAKE_OSX_ARCHITECTURES x86_64 CACHE STRING "" FORCE)
