//! Desktop executable entry point for Marcy.
//!
//! All application initialization, state management, custom protocols, and Tauri IPC commands
//! live in the `marcy_lib` library crate (`src/lib.rs`) so desktop and mobile (Android) targets
//! share a single startup path via `marcy_lib::run()`.

// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Launches the Tauri runtime by delegating to `marcy_lib::run()`.
fn main() {
    marcy_lib::run()
}
