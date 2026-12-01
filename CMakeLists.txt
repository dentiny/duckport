cmake_minimum_required(VERSION 3.20)
set(TARGET_NAME duckport)
project(${TARGET_NAME})
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_program(CARGO_EXECUTABLE cargo REQUIRED)
# Resolve the native protobuf compiler explicitly, including vcpkg installs
# whose tools directory is not on Cargo's PATH.
set(PROTOC_HINTS)
foreach(triplet_var VCPKG_HOST_TRIPLET VCPKG_TARGET_TRIPLET)
  if(DEFINED VCPKG_INSTALLED_DIR AND DEFINED ${triplet_var})
    list(APPEND PROTOC_HINTS
         "${VCPKG_INSTALLED_DIR}/${${triplet_var}}/tools/protobuf")
  endif()
endforeach()
find_program(PROTOC_EXECUTABLE protoc HINTS ${PROTOC_HINTS} REQUIRED)
# Respect the target selected by the DuckDB build, rather than silently building
# for the host.
set(DUCKPORT_RUST_TARGET
    ""
    CACHE STRING "Rust target triple (empty uses the host)")
set(DUCKPORT_CARGO_PROFILE
    "release"
    CACHE STRING "Cargo build profile: release or dev")
if(NOT DUCKPORT_RUST_TARGET AND Rust_CARGO_TARGET)
  set(DUCKPORT_RUST_TARGET "${Rust_CARGO_TARGET}")
endif()
if(DUCKPORT_CARGO_PROFILE STREQUAL "dev")
  set(RUST_PROFILE_DIR debug)
elseif(DUCKPORT_CARGO_PROFILE STREQUAL "release")
  set(RUST_PROFILE_DIR release)
else()
  message(FATAL_ERROR "DUCKPORT_CARGO_PROFILE must be release or dev")
endif()
if(CMAKE_CROSSCOMPILING AND NOT DUCKPORT_RUST_TARGET)
  message(FATAL_ERROR "Cross builds require DUCKPORT_RUST_TARGET")
endif()
if(APPLE AND CMAKE_OSX_ARCHITECTURES MATCHES ";")
  message(
    FATAL_ERROR
      "Build one macOS Rust target at a time; universal archives are not supported"
  )
endif()
set(RUST_BUILD_ENV "PROTOC=${PROTOC_EXECUTABLE}")
if(APPLE AND CMAKE_OSX_DEPLOYMENT_TARGET)
  list(APPEND RUST_BUILD_ENV
       "MACOSX_DEPLOYMENT_TARGET=${CMAKE_OSX_DEPLOYMENT_TARGET}")
endif()
set(RUST_TARGET_DIR "${CMAKE_CURRENT_BINARY_DIR}/rust-target")
set(RUST_TARGET_ARGS)
if(DUCKPORT_BUILD_TEST_FIXTURES)
  list(APPEND RUST_TARGET_ARGS --features test-fixtures)
endif()
set(RUST_LIBRARY_DIR "${RUST_TARGET_DIR}")
if(DUCKPORT_RUST_TARGET)
  list(APPEND RUST_TARGET_ARGS --target "${DUCKPORT_RUST_TARGET}")
  string(APPEND RUST_LIBRARY_DIR "/${DUCKPORT_RUST_TARGET}")
endif()
if(WIN32 AND NOT MINGW)
  set(RUST_LIBRARY_NAME duckport_source.lib)
else()
  set(RUST_LIBRARY_NAME libduckport_source.a)
endif()
set(RUST_LIBRARY "${RUST_LIBRARY_DIR}/${RUST_PROFILE_DIR}/${RUST_LIBRARY_NAME}")
file(GLOB_RECURSE RUST_SOURCES CONFIGURE_DEPENDS
     "${CMAKE_CURRENT_SOURCE_DIR}/rust/src/*.rs")
add_custom_command(
  OUTPUT "${RUST_LIBRARY}"
  COMMAND
    "${CMAKE_COMMAND}" -E env ${RUST_BUILD_ENV} "${CARGO_EXECUTABLE}" build
    --locked --profile "${DUCKPORT_CARGO_PROFILE}" --manifest-path
    "${CMAKE_CURRENT_SOURCE_DIR}/rust/Cargo.toml" --target-dir
    "${RUST_TARGET_DIR}" ${RUST_TARGET_ARGS}
  DEPENDS ${RUST_SOURCES} rust/Cargo.toml rust/Cargo.lock
  WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
  COMMENT "Building open-arrow-access source bridge"
  VERBATIM)
add_custom_target(duckport_rust_build DEPENDS "${RUST_LIBRARY}")
add_library(duckport_source_rust STATIC IMPORTED GLOBAL)
set_target_properties(duckport_source_rust PROPERTIES IMPORTED_LOCATION
                                                      "${RUST_LIBRARY}")
add_dependencies(duckport_source_rust duckport_rust_build)

include_directories(src/include rust/include)
set(EXTENSION_SOURCES
    src/duckport_extension.cpp
    src/source_metadata.cpp
    src/error.cpp
    src/security_options.cpp
    src/storage_options.cpp
    src/blob_secrets.cpp
    src/source/options.cpp
    src/source/reader.cpp
    src/source/source_factory.cpp)
list(
  APPEND
  EXTENSION_SOURCES
  src/sink/copy.cpp
  src/sink/copy_options.cpp
  src/sink/copy_query.cpp
  src/sink/extra_options.cpp
  src/sink/writer.cpp
  src/sink/write_options_ffi.cpp
  src/sink/lance/writer.cpp
  src/sink/parquet/writer.cpp
  src/sink/iceberg/writer.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/pmc.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/csv.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/huggingface.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/xml.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/zenodo.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/dataverse.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/figshare.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/internet_archive.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/federal_register.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/govinfo.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/hathifiles.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/library_of_congress.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/semantic_scholar.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/openstax.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/bhl.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/regulations.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/uspto.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/biorxiv.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/courtlistener.cpp)
list(APPEND EXTENSION_SOURCES src/source/readers/arxiv.cpp)
build_static_extension(${TARGET_NAME} ${EXTENSION_SOURCES})
build_loadable_extension(${TARGET_NAME} " " ${EXTENSION_SOURCES})
# Strip at link time, before DuckDB appends its metadata/signature footer. Linux
# packages otherwise retain large Rust symbol tables and exceed the built-in
# HTTP client's 100 MiB download limit. Dynamic symbols are preserved.
if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  target_link_options(duckport_loadable_extension PRIVATE
                      "$<$<CONFIG:Release>:LINKER:--strip-all>")
  set(DUCKPORT_SIZE_CHECK
      "${CMAKE_CURRENT_SOURCE_DIR}/scripts/check_extension_size.py")
  set_property(
    TARGET duckport_loadable_extension
    APPEND
    PROPERTY LINK_DEPENDS "${DUCKPORT_SIZE_CHECK}")
  add_custom_command(
    TARGET duckport_loadable_extension
    POST_BUILD
    COMMAND
      "${Python3_EXECUTABLE}" "${DUCKPORT_SIZE_CHECK}"
      "$<TARGET_FILE:duckport_loadable_extension>" --configuration "$<CONFIG>"
    COMMENT "Checking the compressed DuckPort community package size"
    VERBATIM)
endif()
find_package(Threads REQUIRED)
foreach(EXTENSION_TARGET duckport_extension duckport_loadable_extension)
  add_dependencies(${EXTENSION_TARGET} duckport_rust_build)
  target_link_libraries(
    ${EXTENSION_TARGET}
    "$<BUILD_INTERFACE:duckport_source_rust>"
    "$<INSTALL_INTERFACE:$<INSTALL_PREFIX>/${INSTALL_LIB_DIR}/${RUST_LIBRARY_NAME}>"
    Threads::Threads
    ${CMAKE_DL_LIBS})
  if(APPLE)
    target_link_libraries(
      ${EXTENSION_TARGET} "-framework Security" "-framework CoreFoundation"
      "-framework SystemConfiguration" "-framework IOKit")
  elseif(WIN32)
    target_link_libraries(
      ${EXTENSION_TARGET}
      ws2_32
      userenv
      bcrypt
      ntdll
      secur32
      crypt32)
  elseif(UNIX)
    target_link_libraries(${EXTENSION_TARGET} m)
  endif()
endforeach()
install(
  TARGETS duckport_extension
  EXPORT "${DUCKDB_EXPORT_SET}"
  LIBRARY DESTINATION "${INSTALL_LIB_DIR}"
  ARCHIVE DESTINATION "${INSTALL_LIB_DIR}")

install(FILES "${RUST_LIBRARY}" DESTINATION "${INSTALL_LIB_DIR}")
