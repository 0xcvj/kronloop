//! Secret-named keys in a job's `env` (`jobs.env`): the CLI never prints
//! their values, `doctor` warns about them and `secret adopt` moves them to
//! the secret store.
use crate::runtime::Runtime;
use kronloop_core::job::Job;
use kronloop_core::kronbot::Kronbot;
use std::collections::BTreeSet;

/// What the CLI prints instead of a secret-named env value.
pub const MASK: &str = "<secret>";

/// The names that count as secrets for `job`: its `secret_keys`, its
/// Kronbot's `default_secret_keys` and every known secret name.
pub fn names_for(job: &Job, bot: Option<&Kronbot>, known: &[String]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = known.iter().cloned().collect();
    names.extend(job.secret_keys.iter().cloned());
    if let Some(bot) = bot {
        names.extend(bot.default_secret_keys.iter().cloned());
    }
    names
}

/// [`names_for`], reading the Kronbot and the known names.
pub async fn names(rt: &Runtime, job: &Job) -> anyhow::Result<BTreeSet<String>> {
    let known = rt.repo.list_known_secret_names().await?;
    let bot = match job.kronbot_id.as_deref() {
        Some(id) => rt.repo.get_kronbot(id).await.ok(),
        None => None,
    };
    Ok(names_for(job, bot.as_ref(), &known))
}

/// `job` with every secret-named env value replaced by [`MASK`].
pub fn masked(job: &Job, names: &BTreeSet<String>) -> Job {
    let mut out = job.clone();
    if let Some(env) = out.env.as_mut() {
        for (key, value) in env.iter_mut() {
            if names.contains(key) {
                *value = MASK.to_string();
            }
        }
    }
    out
}

/// [`masked`] for output: reads the names first.
pub async fn for_output(rt: &Runtime, job: &Job) -> anyhow::Result<Job> {
    Ok(masked(job, &names(rt, job).await?))
}

/// The secret-named env keys that hold a plain (non-empty) value.
pub fn plain_values<'a>(job: &'a Job, names: &BTreeSet<String>) -> Vec<(&'a str, &'a str)> {
    job.env
        .iter()
        .flatten()
        .filter(|(k, v)| names.contains(k.as_str()) && !v.is_empty())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}
