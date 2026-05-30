use kronloop_core::db::Repo;
use kronloop_core::job::Job;

pub async fn job_by_ident(repo: &Repo, ident: &str) -> anyhow::Result<Job> {
    if let Ok(j) = repo.get_job(ident).await {
        return Ok(j);
    }
    if let Some(j) = repo.get_job_by_name(ident).await? {
        return Ok(j);
    }
    anyhow::bail!("no job found with id or name `{ident}`")
}
