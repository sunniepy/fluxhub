cmake_minimum_required(VERSION 3.16)

# 版本号唯一来源：仓库根 VERSION（配置时注入，避免与主版本漂移）。
set(FLUXHUB_VERSION_FILE "${CMAKE_CURRENT_SOURCE_DIR}/../VERSION")
if(NOT EXISTS "${FLUXHUB_VERSION_FILE}")
  message(FATAL_ERROR "缺少版本单一来源文件：${FLUXHUB_VERSION_FILE}")
endif()
file(STRINGS "${FLUXHUB_VERSION_FILE}" FLUXHUB_VERSION LIMIT_COUNT 1)
string(STRIP "${FLUXHUB_VERSION}" FLUXHUB_VERSION)
if(NOT FLUXHUB_VERSION MATCHES "^[0-9]+\\.[0-9]+\\.[0-9]+$")
  message(FATAL_ERROR "VERSION 格式非法（应为 x.y.z）：'${FLUXHUB_VERSION}'")
endif()

project(fluxhub-qt6 VERSION ${FLUXHUB_VERSION} LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

# Qt6 WebEngine：QWebEngineView 需要一个独立进程与 GL 上下文，运行时必须有显示。
find_package(Qt6 6.2 REQUIRED COMPONENTS Core Gui Widgets WebEngineWidgets WebChannel)

# Rust 内核以 cdylib 形式链接，壳层只经 shell::capi 的 C ABI 调用。
# 先构建：cargo build --release -p fluxhub（产物 libfluxhub.so）
set(FLUXHUB_LIB "" CACHE FILEPATH "Path to libfluxhub.so")

if(NOT FLUXHUB_LIB)
  foreach(candidate
      "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/target/release/libfluxhub.so"
      "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/target/debug/libfluxhub.so")
    if(EXISTS "${candidate}")
      set(FLUXHUB_LIB "${candidate}")
      break()
    endif()
  endforeach()
endif()

if(NOT FLUXHUB_LIB OR NOT EXISTS "${FLUXHUB_LIB}")
  message(FATAL_ERROR
    "libfluxhub.so 未找到。先在 src-tauri 执行 `cargo build --release`，"
    "或传 -DFLUXHUB_LIB=<绝对路径>。")
endif()

add_executable(fluxhub-qt6
  src/main.cpp
  src/host_bridge.cpp
  src/host_bridge.h)

target_include_directories(fluxhub-qt6 PRIVATE src)
target_compile_definitions(fluxhub-qt6 PRIVATE FLUXHUB_VERSION="${FLUXHUB_VERSION}")
target_link_libraries(fluxhub-qt6 PRIVATE
  Qt6::Widgets
  Qt6::WebEngineWidgets
  Qt6::WebChannel
  "${FLUXHUB_LIB}")

# 让可执行文件在构建目录里也能找到 libfluxhub.so，不用改 LD_LIBRARY_PATH。
get_filename_component(FLUXHUB_LIB_DIR "${FLUXHUB_LIB}" DIRECTORY)
set_target_properties(fluxhub-qt6 PROPERTIES
  BUILD_RPATH "${FLUXHUB_LIB_DIR}"
  INSTALL_RPATH "$ORIGIN")

install(TARGETS fluxhub-qt6 RUNTIME DESTINATION bin)
