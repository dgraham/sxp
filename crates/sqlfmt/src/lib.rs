//! PostgreSQL SQL formatting.
//!
//! Use [`SqlFormatter::format`] for output, and set
//! [`FormatOptions::layout`] to [`FormatLayout::Compact`] for
//! one-line-per-statement formatting.

mod format;

pub use format::{FormatLayout, FormatLayoutParseError, FormatOptions, SqlFormatter};
