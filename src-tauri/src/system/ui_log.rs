//! Lets the web UI write diagnostics into the client's terminal log, the WebView console is not visible there

/// One line from the UI, e.g. `[nav]  ms` or `[jank] main thread blocked  ms`.
///
/// # Arguments
/// * `line` - String
#[tauri::command]
pub fn ui_log(line: String) {
    // Keep it to one bounded line: the text comes from the page
    let clean: String = line.chars().filter(|c| !c.is_control()).take(500).collect();
    println!("[UI] {}", clean);
}
