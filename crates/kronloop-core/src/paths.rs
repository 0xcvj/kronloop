use crate::errors::{CoreError, CoreResult};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Dirs {
    pub data: PathBuf,
    pub prompts: PathBuf,
    pub logs: PathBuf,
    pub runs: PathBuf,
    pub backups: PathBuf,
}

impl Dirs {
    pub fn resolve() -> CoreResult<Self> {
        let data = if let Ok(env) = std::env::var("KRONLOOP_DATA_DIR") {
            PathBuf::from(env)
        } else {
            let proj = directories::ProjectDirs::from("app", "Kronloop", "Kronloop")
                .ok_or_else(|| CoreError::Config("cannot resolve platform data dir".into()))?;
            proj.data_dir().to_path_buf()
        };
        let prompts = data.join("prompts");
        let logs = data.join("logs");
        let runs = data.join("runs");
        let backups = data.join("backups");
        Ok(Self {
            data,
            prompts,
            logs,
            runs,
            backups,
        })
    }

    pub fn ensure(&self) -> CoreResult<()> {
        for d in [
            &self.data,
            &self.prompts,
            &self.logs,
            &self.runs,
            &self.backups,
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }

    pub fn db_path(&self) -> PathBuf {
        self.data.join("kronloop.db")
    }

    pub fn prompt_path(&self, job_id: &str) -> PathBuf {
        self.prompts.join(format!("{job_id}.md"))
    }

    pub fn log_path(&self, run_id: &str) -> PathBuf {
        self.logs.join(format!("{run_id}.log"))
    }

    pub fn lock_path(&self, job_id: &str) -> PathBuf {
        self.runs.join(format!("{job_id}.lock"))
    }

    pub fn backup_path(&self, iso_stamp: &str) -> PathBuf {
        self.backups.join(format!("relay-{iso_stamp}.db"))
    }

    pub fn archive_prompt_path(&self, job_id: &str) -> PathBuf {
        self.prompts.join(".archive").join(format!("{job_id}.md"))
    }
}

pub fn expand_home(p: &Path) -> CoreResult<PathBuf> {
    let s = p.to_string_lossy();
    if let Some(stripped) = s.strip_prefix("~/") {
        let home = directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .ok_or_else(|| CoreError::Config("no home dir".into()))?;
        Ok(home.join(stripped))
    } else {
        Ok(p.to_path_buf())
    }
}
