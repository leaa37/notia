// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Log, recent lines for «Exportar diagnóstico» and the panic hook.
    notia_app::diagnostics::init_logging();

    // A worker process of the app (speaker separation and final pass).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = notia_app::run_worker(&args) {
        std::process::exit(code);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if notia_app::server::daemon::requested(std::env::args()) {
        std::process::exit(notia_app::server::daemon::run(std::env::args().skip(1).collect()));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if notia_app::server::headless::requested(std::env::args()) {
        std::process::exit(notia_app::server::headless::run(std::env::args().skip(1).collect()));
    }

    #[cfg(feature = "app")]
    notia_lib::run();

    #[cfg(not(feature = "app"))]
    {
        eprintln!("Esta compilación de Notia solo incluye el modo servidor: ejecutala con --headless.");
        std::process::exit(2);
    }
}
