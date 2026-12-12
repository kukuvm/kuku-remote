//! Thin Tauri-runtime adapter over `kuku_remote::frame_ws` (`docs/11` §8.6 & `docs/12` §2.2).
//!
//! All RFC 6455 binary WebSocket framing, single-use ticket authentication (including per-window
//! concurrent multi-display `issue_for_slot` bindings), and H.264/audio/input pump logic live in
//! `kuku_remote::frame_ws` so both `src-tauri` (Win/Mac/Linux/iOS/Android) and `src-ohos`
//! (HarmonyOS `ArkWeb` + Node-API) share the exact same loopback engine.

pub use kuku_remote::frame_ws::{
    ClientsMap, FrameWsTicketStore, is_trusted_local_origin, is_valid_loopback_host_header,
    spawn_frame_ws_server_on_handle, try_decode_client_ws_frame,
};

/// Spawns the localhost binary WebSocket frame & input server on `127.0.0.1:0` using Tauri's Tokio
/// runtime handle and returns the bound port.
pub fn spawn_frame_ws_server(clients: ClientsMap, tickets: FrameWsTicketStore) -> u16 {
    let handle = tauri::async_runtime::handle();
    spawn_frame_ws_server_on_handle(handle.inner(), clients, tickets)
}
