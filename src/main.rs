mod ui;

use std::process::ExitCode;

use futures::channel::mpsc;
use kalpa_quick_menu::platform;

const INSTANCE_NAME: &str = "kalpa-quick-menu-single-instance";

fn main() -> ExitCode {
    // Logging first so every later step, including the duplicate-instance
    // exit and the index scan, is recorded through the same backend.
    platform::logging::init();

    // Check the mutex before doing any expensive work: a second instance must
    // exit without scanning the Start Menu.
    let Some(_instance) = platform::single_instance::acquire(INSTANCE_NAME) else {
        log::info!("another instance is already running; exiting silently");
        return ExitCode::SUCCESS;
    };

    let index = platform::load_app_index();
    platform::log_index(&index);

    let (hotkey_tx, hotkey_rx) = mpsc::unbounded();
    if let Err(error) = platform::hotkey::spawn(hotkey_tx) {
        log::error!("failed to install the global hotkey hook: {error}");
        return ExitCode::FAILURE;
    }
    log::info!("global Win+Space hotkey hook installed");

    gpui_kit::application()
        .with_quit_mode(gpui_kit::QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::install(cx, hotkey_rx, index);
        });

    ExitCode::SUCCESS
}
