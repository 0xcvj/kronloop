use crate::cron;
use crate::errors::{CoreError, CoreResult};
use crate::job::NewJob;

fn err(field: &str, msg: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: msg.into(),
    }
}

fn valid_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

pub fn validate_new(nj: &NewJob) -> CoreResult<()> {
    if nj.name.trim().is_empty() {
        return Err(err("name", "cannot be empty"));
    }
    if nj.name.len() > 64 {
        return Err(err("name", "max 64 characters"));
    }
    if !nj.name.chars().all(valid_name_char) {
        return Err(err("name", "only letters, digits, `-`, `_`"));
    }
    if nj.prompt_body.trim().is_empty() {
        return Err(err("prompt_body", "cannot be empty"));
    }
    cron::validate_expression(&nj.cron).map_err(|e| err("cron", e.to_string()))?;
    if let Some(t) = nj.timeout_sec {
        if !(1..=86_400).contains(&t) {
            return Err(err("timeout_sec", "must be between 1 and 86400"));
        }
    }
    if let Some(ref tools) = nj.allowed_tools {
        for t in tools {
            if t.trim().is_empty() {
                return Err(err("allowed_tools", "entries cannot be blank"));
            }
        }
    }
    Ok(())
}
