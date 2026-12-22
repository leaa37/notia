//! Tauri host of Notia (feature `app`). Without that feature the crate only
//! provides the headless binary (`notia --headless`), which needs no Tauri.

#[cfg(all(feature = "app", any(target_os = "windows", target_os = "linux")))]
mod desktop_tray;
#[cfg(all(feature = "app", target_os = "android"))]
mod android_backend;
#[cfg(feature = "app")]
mod desktop_windows;
#[cfg(feature = "app")]
mod tauri_host;
#[cfg(feature = "app")]
mod window_tabs;

#[cfg(feature = "app")]
pub use tauri_host::run;
