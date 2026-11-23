//! The brand mark and wordmark, copied from the static build so both shells draw the same logo.
//! Inline rather than an <img> so the paths inherit `currentColor` like every other icon.

/// The circular mark.
pub const MARK: &str = r#"<svg class="brand__mark" viewBox="0 0 100 100" aria-hidden="true" focusable="false"><path fill="currentColor" fill-rule="evenodd" d="M0 100V50a50 50 0 0 1 100 0v50Zm24-31V50a26 26 0 0 1 52 0v19a7 7 0 0 1-7 7H31a7 7 0 0 1-7-7"/></svg>"#;

/// The illustrated missing-page character, shared with the static 404.
pub const NOT_FOUND_ART: &str = include_str!("../../../../static/brand/404-art.svg");

/// The wordmark.
pub const WORDMARK: &str = r#"<svg class="brand__wordmark" viewBox="0 0 439 125" aria-hidden="true" focusable="false"><path fill="currentColor" fill-rule="evenodd" d="M0 0h50a50 50 0 0 1 0 100H0Zm24 69V31a7 7 0 0 1 7-7h19a26 26 0 0 1 0 52H31a7 7 0 0 1-7-7m160.5-44H147a37.5 37.5 0 0 0 0 75h37.5V82H147a19.5 19.5 0 0 1-11.032-3.421 5.25 5.25 0 0 1 2.97-9.579H184.5V56h-45.562a5.25 5.25 0 0 1-2.97-9.579A19.5 19.5 0 0 1 147 43h37.5Zm84 0H231a37.5 37.5 0 0 0 0 75h37.5V82H231a19.5 19.5 0 0 1 0-39h37.5Zm9.5 75V61a37.5 37.5 0 0 1 75 0v39h-18v-7.75a5.25 5.25 0 0 0-5.25-5.25h-28.5a5.25 5.25 0 0 0-5.25 5.25V100Zm18-31.25V61a19.5 19.5 0 0 1 39 0v7.75a5.25 5.25 0 0 1-5.25 5.25h-28.5a5.25 5.25 0 0 1-5.25-5.25M439 25v39a37.5 37.5 0 0 1-50 35.355 5.25 5.25 0 0 0-7 4.95V125h-18V25h18v39a19.5 19.5 0 0 0 39 0V25Z"/></svg>"#;
