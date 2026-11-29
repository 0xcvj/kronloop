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

    /// `<data>/owner/`: shared by all bots, owner rank; bots cannot write here.
    pub fn owner_dir(&self) -> PathBuf {
        self.data.join("owner")
    }
    pub fn owner_profile_path(&self) -> PathBuf {
        self.owner_dir().join("profile.md")
    }
    /// `kronbots/<bot>/run/<run>/`: drop file, manifest and context for one run.
    pub fn kronbot_run_dir(&self, bot: &str, run: &str) -> PathBuf {
        self.kronbot_dir(bot).join("run").join(run)
    }
    /// `kronbots/<bot>/memory-snapshots/objects/`: before-copies stored once by hash.
    pub fn kronbot_objects_dir(&self, bot: &str) -> PathBuf {
        self.kronbot_snapshots_dir(bot).join("objects")
    }
    /// `kronbots/<bot>/consolidations/<id>/`: one sleep run's scratch area.
    pub fn kronbot_consolidation_dir(&self, bot: &str, id: &str) -> PathBuf {
        self.kronbot_dir(bot).join("consolidations").join(id)
    }

    /// Creates the layout 2 folders (spec §4.1) for `bot`, plus the shared
    /// owner folder. Idempotent; never creates or touches a file.
    pub fn ensure_kronbot_layout2(&self, bot: &str) -> CoreResult<()> {
        let memory = self.kronbot_memory_dir(bot);
        for sub in [
            "skills",
            "projects",
            "decisions",
            "facts",
            "people",
            "digests/day",
            "digests/week",
            "digests/month",
            "archive",
            "legacy",
        ] {
            std::fs::create_dir_all(memory.join(sub))?;
        }
        std::fs::create_dir_all(self.kronbot_objects_dir(bot))?;
        std::fs::create_dir_all(self.kronbot_dir(bot).join("run"))?;
        std::fs::create_dir_all(self.kronbot_dir(bot).join("consolidations"))?;
        std::fs::create_dir_all(self.owner_dir())?;
        Ok(())
    }

    pub fn db_path(&self) -> PathBuf {
        self.data.join("kronloop.db")
    }

    /// The secrets file (`secrets_backend = file`): `<data>/secrets.json`.
    pub fn secrets_path(&self) -> PathBuf {
        self.data.join("secrets.json")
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

/// The owner's home folder (`$HOME` on Linux and macOS).
pub fn home_dir() -> CoreResult<PathBuf> {
    directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .ok_or_else(|| CoreError::Config("no home dir".into()))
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
    #[test]
    fn layout2_dirs_created() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        assert_eq!(d.owner_dir(), tmp.path().join("owner"));
        assert_eq!(d.owner_profile_path(), tmp.path().join("owner/profile.md"));
        assert_eq!(
            d.kronbot_run_dir("b", "r1"),
            tmp.path().join("kronbots/b/run/r1")
        );
        assert_eq!(
            d.kronbot_objects_dir("b"),
            tmp.path().join("kronbots/b/memory-snapshots/objects")
        );
        assert_eq!(
            d.kronbot_consolidation_dir("b", "c1"),
            tmp.path().join("kronbots/b/consolidations/c1")
        );
        d.ensure_kronbot_layout2("b").unwrap();
        let m = d.kronbot_memory_dir("b");
        for sub in [
            "skills",
            "projects",
            "decisions",
            "facts",
            "people",
            "digests/day",
            "digests/week",
            "digests/month",
            "archive",
            "legacy",
        ] {
            assert!(m.join(sub).is_dir(), "missing memory/{sub}");
        }
        assert!(d.kronbot_objects_dir("b").is_dir());
        assert!(d.kronbot_dir("b").join("run").is_dir());
        assert!(d.kronbot_dir("b").join("consolidations").is_dir());
        assert!(d.owner_dir().is_dir());
        // Layout 2 does not create the layout 1 files, nor any file at all.
        assert!(!m.join("MEMORY.md").exists());
        assert!(!m.join("playbook.md").exists());
        assert!(!d.owner_profile_path().exists());
        // Idempotent, and leaves existing content alone.
        std::fs::write(m.join("projects/x.md"), "keep").unwrap();
        d.ensure_kronbot_layout2("b").unwrap();
        assert_eq!(
            std::fs::read_to_string(m.join("projects/x.md")).unwrap(),
            "keep"
        );
    }
}
