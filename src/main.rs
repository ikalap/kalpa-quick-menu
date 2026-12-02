use kalpa_quick_menu::platform;

fn main() {
    let index = platform::load_app_index();
    platform::log_index(&index);
}
