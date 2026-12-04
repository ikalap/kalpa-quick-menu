//! Windows adapters: application enumeration, locale-aware sorting, logging.

pub mod apps;
pub mod config;
pub mod display;
pub mod hotkey;
pub mod launch;
pub mod logging;
pub mod single_instance;
pub mod sort;
pub mod toggle;

pub use apps::load_app_index;
pub use config::load_shortcuts;
pub use logging::log_index;
