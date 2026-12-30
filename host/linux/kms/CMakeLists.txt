# Compositor-independent build of the upstream Linux host: DRM/KMS capture and
# uinput input (Weston, GNOME, KDE, X11). -DTAILREMOTE_MPP=ON adds Rockchip.
cmake_minimum_required(VERSION 3.20)
project(TailRemoteKms LANGUAGES C)
set(CMAKE_C_STANDARD 11)
set(CMAKE_C_EXTENSIONS ON)
option(TAILREMOTE_MPP "Rockchip MPP + RGA encoder" OFF)
if(NOT DEFINED TAILREMOTE_VERSION)
  set(TAILREMOTE_VERSION "2.5.1")
endif()

get_filename_component(UP "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
set(SHARED "${UP}/../shared")

set(TAILRTC_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(TAILRTC_CRYPTO_BACKEND "openssl" CACHE STRING "" FORCE)
set(TAILRTC_DTLS_SERVER_ONLY ON CACHE BOOL "" FORCE)
add_subdirectory("${UP}/../tailrtc" "${CMAKE_CURRENT_BINARY_DIR}/tailrtc")

find_package(PkgConfig REQUIRED)
pkg_check_modules(DRM REQUIRED IMPORTED_TARGET libdrm)
pkg_check_modules(WAYLAND_CLIENT REQUIRED IMPORTED_TARGET wayland-client)
pkg_check_modules(PIPEWIRE QUIET IMPORTED_TARGET libpipewire-0.3)

set(SRCS
  tr_json.c tr_proc.c util/tr_proc_spawn.c util/tr_curl.c util/tr_diag.c
  tr_settings.c tr_tailscale.c
  transfer/tr_transfer.c transfer/tr_transfer_clipboard.c transfer/tr_transfer_export.c
  wol/tr_wol.c wol/tr_wol_cache.c wol/tr_wol_relay.c
  mdns/tr_mdns.c
  host/tr_host.c host/tr_host_lock.c host/tr_host_tailscale.c host/tr_host_http.c
  host/tr_tailscale_proxy_peer.c host/tr_host_status.c host/tr_host_display.c
  host/tr_host_peers.c host/focus/tr_host_focus.c host/tr_host_media.c
  host/media/tr_host_startup.c host/tr_host_offer.c host/tr_host_sessions.c
  host/tr_host_transfer.c host/tr_update.c
  capture/tr_cursor_hash.c
  encoder/tr_encoder_nvenc.c encoder/tr_encoder_nvenc_probe.c encoder/tr_nvenc_scale.c
  encoder/tr_encoder_vaapi.c encoder/tr_vaapi_device.c encoder/tr_vaapi_upload.c
  encoder/tr_vaapi_bitstream.c encoder/tr_vaapi_buffers.c encoder/tr_sw_csc.c
  encoder/tr_encoder_sw.c encoder/tr_encoder.c
  input/tr_stylus_uinput.c tr_clipboard_wayland.c
  cli/tr_cli_http.c cli/tr_cli_service.c cli/tr_cli_direct_wake.c
  tailhttp/tailhttp.c tailhttp/tailhttp_request.c tailhttp/tailhttp_response.c
  main.c
)
list(TRANSFORM SRCS PREPEND "${UP}/src/")

add_executable(tailremote ${SRCS} capture.c input.c stubs.c
  "${SHARED}/TailOpus.c" "${SHARED}/MiniQr.c")
target_include_directories(tailremote PRIVATE
  "${UP}/include" "${UP}/src" "${SHARED}" "${CMAKE_CURRENT_SOURCE_DIR}")
target_compile_definitions(tailremote PRIVATE
  _GNU_SOURCE TAILREMOTE_VERSION="${TAILREMOTE_VERSION}" TAILREMOTE_HAS_VAAPI=1)
target_compile_options(tailremote PRIVATE -O2 -Wall -Wextra -Wno-format-truncation)
target_link_libraries(tailremote PRIVATE
  tailrtc PkgConfig::DRM PkgConfig::WAYLAND_CLIENT dl pthread m)

if(PIPEWIRE_FOUND)
  target_sources(tailremote PRIVATE "${UP}/src/tr_audio_pipewire.c")
  target_compile_definitions(tailremote PRIVATE TAILREMOTE_HAS_PIPEWIRE=1)
  target_link_libraries(tailremote PRIVATE PkgConfig::PIPEWIRE)
else()
  target_sources(tailremote PRIVATE nullaudio.c)
endif()

if(TAILREMOTE_MPP)
  target_sources(tailremote PRIVATE encoder_mpp.c)
  target_compile_definitions(tailremote PRIVATE TAILREMOTE_HAS_MPP=1)
  target_link_libraries(tailremote PRIVATE rockchip_mpp rga)
endif()
