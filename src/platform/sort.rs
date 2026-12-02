use std::cmp::Ordering;

use windows::Win32::Globalization::{
    CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringEx, NORM_IGNORECASE,
};
use windows::core::PCWSTR;

/// Compares display names using the current user's default locale.
///
/// This is the production comparator injected into the pure core index.
/// It is case-insensitive and therefore gives Chinese names pinyin order on
/// a Chinese Windows installation.
pub fn compare_display_names(a: &str, b: &str) -> Ordering {
    let a_wide: Vec<u16> = a.encode_utf16().collect();
    let b_wide: Vec<u16> = b.encode_utf16().collect();

    // A NULL locale name selects LOCALE_NAME_USER_DEFAULT.
    let result = unsafe {
        CompareStringEx(
            PCWSTR::null(),
            NORM_IGNORECASE,
            &a_wide,
            &b_wide,
            None,
            None,
            None,
        )
    };

    match result {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_GREATER_THAN => Ordering::Greater,
        CSTR_EQUAL => Ordering::Equal,
        // CompareStringEx returns 0 on failure. Keep sorting deterministic.
        _ => a_wide.cmp(&b_wide),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_is_case_insensitive() {
        assert_eq!(compare_display_names("chrome", "Chrome"), Ordering::Equal);
    }
}
