//! The box checks before a boxed run (spec §4.5). The probe itself lives in
//! core (`kronloop_core::box_probe`) so health can run it too.

pub use kronloop_core::box_probe::{probe, unavailable_text, PROBE_ENV};

use kronloop_core::job::Job;
use kronloop_core::paths::Dirs;

/// Why a boxed run may not start: the run row's `disposition_detail` and
/// the run log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub detail: String,
    pub text: String,
}

/// `disposition_detail` of a boxed run refused because the box can't start.
pub fn refused_detail(reason: &str) -> String {
    format!("box_unavailable: {reason}")
}

/// `None` when a boxed run may start. Checked in order: the working folder
/// (the same rules as at save; a folder deleted since, or a job saved
/// before the rule, fails here), the box itself, then the probe.
pub fn boxed_run_refusal(dirs: &Dirs, job: &Job) -> Option<Refusal> {
    let plain = |reason: &str| Refusal {
        detail: refused_detail(reason),
        text: format!("Box unavailable: {reason}."),
    };
    match (job.cwd.as_deref(), job.kronbot_id.is_some()) {
        (None, false) => return Some(plain("the job has no working folder")),
        (Some(cwd), kronbot_job) => {
            let home = match kronloop_core::paths::home_dir() {
                Ok(home) => home,
                Err(error) => return Some(plain(&error.to_string())),
            };
            let checked =
                kronloop_core::schema::check_boxed_cwd(Some(cwd), kronbot_job, &dirs.data, &home);
            if let Err(error) = checked {
                let message = match error {
                    kronloop_core::CoreError::Validation { message, .. } => message,
                    other => other.to_string(),
                };
                let reason = message.trim().trim_end_matches('.');
                return Some(Refusal {
                    detail: refused_detail(&format!("working folder not allowed: {reason}")),
                    text: format!("Box unavailable: the working folder is not allowed ({reason})."),
                });
            }
        }
        (None, true) => {}
    }
    if let Err(error) = crate::ask_hook::job_box(dirs, job) {
        return Some(plain(&format!("{error:#}")));
    }
    let reason = probe().err()?;
    Some(Refusal {
        detail: refused_detail(&reason),
        text: unavailable_text(&reason),
    })
}
