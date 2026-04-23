use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum Trigger {
    Scheduled,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Run {
    pub id: String,
    pub job_id: String,
    pub trigger: Trigger,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<i64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub timed_out: bool,
    pub log_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFilters {
    pub job_id: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub only_failed: bool,
    pub limit: i64,
    pub offset: i64,
}

impl Default for RunFilters {
    fn default() -> Self {
        Self {
            job_id: None,
            since: None,
            until: None,
            only_failed: false,
            limit: 100,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct HeatmapDay {
    pub day: String,      // "YYYY-MM-DD"
    pub total: i64,
    pub failures: i64,
}
