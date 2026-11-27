use crate::cron;
use crate::errors::{CoreError, CoreResult};
use crate::job::{Job, JobPatch, NewJob};

fn err(field: &str, msg: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: msg.into(),
    }
}

fn valid_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn check_name(name: &str) -> CoreResult<()> {
    if name.trim().is_empty() {
        return Err(err("name", "cannot be empty"));
    }
    if name.len() > 64 {
        return Err(err("name", "max 64 characters"));
    }
    if !name.chars().all(valid_name_char) {
        return Err(err("name", "only letters, digits, `-`, `_`"));
    }
    Ok(())
}

fn check_prompt_body(s: &str) -> CoreResult<()> {
    if s.trim().is_empty() {
        return Err(err("prompt_body", "cannot be empty"));
    }
    Ok(())
}

fn check_timeout_sec(t: i64) -> CoreResult<()> {
    if !(1..=86_400).contains(&t) {
        return Err(err("timeout_sec", "must be between 1 and 86400"));
    }
    Ok(())
}

fn check_allowed_tools(tools: &[String]) -> CoreResult<()> {
    for t in tools {
        if t.trim().is_empty() {
            return Err(err("allowed_tools", "entries cannot be blank"));
        }
    }
    Ok(())
}

/// "Full access, ask first" runs Claude Code with full access behind the
/// Kronloop hook: it cannot be combined with skipping all checks, and only
/// Claude Code has the hook.
pub fn check_ask_first(
    ask_first: bool,
    dangerously_skip_permissions: bool,
    runtime: crate::runtime::RuntimeKind,
) -> CoreResult<()> {
    if !ask_first {
        return Ok(());
    }
    if dangerously_skip_permissions {
        return Err(err(
            "ask_first",
            "Full access, ask first can't be combined with Skip all checks.",
        ));
    }
    if runtime != crate::runtime::RuntimeKind::Claude {
        return Err(err(
            "ask_first",
            "Full access, ask first needs Claude Code.",
        ));
    }
    Ok(())
}

pub fn validate_new(nj: &NewJob) -> CoreResult<()> {
    if let Some(runtime) = &nj.runtime {
        crate::runtime::validate_runtime(runtime)?;
    }
    if let Some(model) = &nj.model {
        crate::runtime::validate_model("model", model)?;
    }
    check_name(&nj.name)?;
    check_prompt_body(&nj.prompt_body)?;
    cron::validate_expression(&nj.cron).map_err(|e| err("cron", e.to_string()))?;
    if let Some(t) = nj.timeout_sec {
        check_timeout_sec(t)?;
    }
    if let Some(ref tools) = nj.allowed_tools {
        check_allowed_tools(tools)?;
    }
    Ok(())
}

pub fn validate_patch(patch: &JobPatch, current: &Job) -> CoreResult<()> {
    if matches!(
        current.kind,
        crate::job::JobKind::Consolidation | crate::job::JobKind::DueCheck
    ) {
        return Err(err("kind", "system jobs cannot be edited"));
    }
    if let Some(Some(runtime)) = &patch.runtime {
        crate::runtime::validate_runtime(runtime)?;
    }
    if let Some(Some(model)) = &patch.model {
        crate::runtime::validate_model("model", model)?;
    }
    if let Some(ref name) = patch.name {
        if name != &current.name {
            check_name(name)?;
        }
    }
    if let Some(ref cron) = patch.cron {
        cron::validate_expression(cron).map_err(|e| err("cron", e.to_string()))?;
    }
    if let Some(ref body) = patch.prompt_body {
        check_prompt_body(body)?;
    }
    if let Some(t) = patch.timeout_sec {
        check_timeout_sec(t)?;
    }
    if let Some(Some(ref tools)) = patch.allowed_tools {
        check_allowed_tools(tools)?;
    }
    Ok(())
}
