mod ui;

use std::process::ExitCode;

use futures::channel::mpsc;
use kalpa_quick_menu::core::shortcuts;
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

    // Load (and on first start create) config.json before registering hotkeys.
    // The hotkey thread owns the id-to-action table and refreshes it itself
    // when the file changes, so this snapshot is only the initial state.
    let shortcuts = platform::load_shortcuts();
    let custom_actions: Vec<_> = shortcuts.actions().cloned().collect();

    let (hotkey_tx, hotkey_rx) = mpsc::unbounded();
    let registered = match platform::hotkey::spawn(hotkey_tx, custom_actions) {
        Ok(registered) => registered,
        Err(error) => {
            log::error!("failed to register the global hotkey: {error}");
            return ExitCode::FAILURE;
        }
    };
    log::info!("{} custom shortcut(s) registered", registered.len());

    // The panel is a projection of the configuration filtered by what the
    // hotkey thread actually managed to register.
    let registered_hotkeys: Vec<_> = registered.iter().map(|action| action.hotkey).collect();
    let reference_sections = shortcuts::reference_sections(&shortcuts.groups, &registered_hotkeys);

    gpui_kit::application()
        .with_quit_mode(gpui_kit::QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::install(cx, hotkey_rx, index, reference_sections);
        });

    ExitCode::SUCCESS
}
