//! The commands the UI calls. Each takes and returns plain data, so that a native Android app can later call the
//! same sahai-core functions through UniFFI instead.

/// The address of the T3 server that `input` names, as sign-in will use it.
#[tauri::command]
fn server_address(input: String) -> Result<String, String> {
    sahai_core::server_address(&input)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![server_address])
        .run(tauri::generate_context!())
        .expect("Tauri app");
}
