//! "Ask me first" (spec `2026-11-27-kronbot-ask-first-design.md`): the
//! checker Claude Code's `PreToolUse` hook calls before every tool use.
//!
//! `matcher` decides, in plain Rust and without I/O, whether a tool call
//! matches an enabled rule; `shell` splits a shell command line into simple
//! commands for it. This is a seatbelt, not a wall (spec §8).

pub mod matcher;
pub mod shell;
