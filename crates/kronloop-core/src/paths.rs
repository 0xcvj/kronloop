use crate::errors::{CoreError, CoreResult};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Dirs {
    pub data: PathBuf,
    pub prompts: PathBuf,
    pub logs: PathBuf,
    pub runs: PathBuf,
    pub backups: PathBuf,
    pub kronbots: PathBuf,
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
        let kronbots = data.join("kronbots");
        Ok(Self {
            data,
            prompts,
            logs,
            runs,
            backups,
            kronbots,
        })
    }

    pub fn ensure(&self) -> CoreResult<()> {
        for d in [
            &self.data,
            &self.prompts,
            &self.logs,
            &self.runs,
            &self.backups,
            &self.kronbots,
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }

    pub fn kronbot_dir(&self, id: &str) -> PathBuf {
        self.kronbots.join(id)
    }
    pub fn kronbot_memory_dir(&self, id: &str) -> PathBuf {
        self.kronbot_dir(id).join("memory")
    }
    pub fn kronbot_snapshots_dir(&self, id: &str) -> PathBuf {
        self.kronbot_dir(id).join("memory-snapshots")
    }
    pub fn kronbot_agent_path(&self, id: &str) -> PathBuf {
        self.kronbot_dir(id).join("agent.md")
    }

    pub fn ensure_kronbot(&self, id: &str) -> CoreResult<()> {
        std::fs::create_dir_all(self.kronbot_memory_dir(id))?;
        std::fs::create_dir_all(self.kronbot_snapshots_dir(id))?;
        for name in ["MEMORY.md", "HISTORY.md"] {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.kronbot_memory_dir(id).join(name))
            {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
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

    pub fn bot_lock_path(&self, bot_id: &str) -> PathBuf {
        self.data.join("locks").join(format!("bot-{bot_id}.lock"))
    }

    pub fn upkeep_lock_path(&self) -> PathBuf {
        self.data.join("locks/upkeep.lock")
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

#[cfg(test)]
mod tests {
    use super::*;
    fn dirs(root: &Path) -> Dirs {
        Dirs {
            data: root.into(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        }
    }
    #[test]
    fn paths_under_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        d.ensure().unwrap();
        assert!(d.kronbots.is_dir());
        assert_eq!(d.kronbot_dir("id"), tmp.path().join("kronbots/id"));
        assert_eq!(
            d.kronbot_agent_path("id"),
            tmp.path().join("kronbots/id/agent.md")
        );
        assert_eq!(
            d.kronbot_memory_dir("id"),
            tmp.path().join("kronbots/id/memory")
        );
        assert_eq!(
            d.kronbot_snapshots_dir("id"),
            tmp.path().join("kronbots/id/memory-snapshots")
        );
    }
    #[test]
    fn ensure_kronbot_creates_memory_files() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        d.ensure_kronbot("id").unwrap();
        let m = d.kronbot_memory_dir("id");
        assert_eq!(std::fs::read_to_string(m.join("MEMORY.md")).unwrap(), "");
        assert_eq!(std::fs::read_to_string(m.join("HISTORY.md")).unwrap(), "");
        std::fs::write(m.join("MEMORY.md"), "keep").unwrap();
        d.ensure_kronbot("id").unwrap();
        assert_eq!(
            std::fs::read_to_string(m.join("MEMORY.md")).unwrap(),
            "keep"
        );
        assert!(d.kronbot_snapshots_dir("id").is_dir());
    }
}
