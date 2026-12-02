//! Windows adapters: application enumeration, locale-aware sorting, logging.

pub mod apps;
pub mod logging;
pub mod sort;

pub use apps::load_app_index;
pub use logging::log_index;
