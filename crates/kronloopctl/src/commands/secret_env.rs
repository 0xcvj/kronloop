//! Secret-named keys in a job's `env` (`jobs.env`): the CLI never prints
//! their values, `doctor` warns about them and `secret adopt` moves them to
//! the secret store. The rule itself lives in `kronloop_core::secrets`, so
//! the app masks the same names.
use crate::runtime::Runtime;
use kronloop_core::job::Job;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::secrets;
use std::collections::BTreeSet;

/// The names that count as secrets for `job`: its `secret_keys`, its
/// Kronbot's `default_secret_keys` and every known secret name.
pub fn names_for(job: &Job, bot: Option<&Kronbot>, known: &[String]) -> BTreeSet<String> {
    secrets::env_secret_names(job, bot, known)
}

/// [`names_for`], reading the Kronbot and the known names.
pub async fn names(rt: &Runtime, job: &Job) -> anyhow::Result<BTreeSet<String>> {
    Ok(secrets::job_env_secret_names(&rt.repo, job).await?)
}

/// `job` with every secret-named env value masked, for output.
pub async fn for_output(rt: &Runtime, job: &Job) -> anyhow::Result<Job> {
    Ok(secrets::masked_job(&rt.repo, job).await?)
}

/// The secret-named env keys that hold a plain (non-empty) value.
pub fn plain_values<'a>(job: &'a Job, names: &BTreeSet<String>) -> Vec<(&'a str, &'a str)> {
    secrets::plain_env_values(job, names)
}
