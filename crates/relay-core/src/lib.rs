//! Core domain types and persistence for Relay.
//!
//! This crate has no Tauri or GUI dependency. It is drivable by the
//! `relay-run` binary, the Tauri backend, and integration tests alike.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(2 + 2, 4);
    }
}
