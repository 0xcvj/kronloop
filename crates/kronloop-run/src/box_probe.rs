//! The box probe before a boxed run (spec §4.5). The check itself lives in
//! core (`kronloop_core::box_probe`) so health can run it too.

pub use kronloop_core::box_probe::{probe, unavailable_text, PROBE_ENV};

/// `disposition_detail` of a boxed run refused because the box can't start.
pub fn refused_detail(reason: &str) -> String {
    format!("box_unavailable: {reason}")
}
