use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("validation failed on field `{field}`: {message}")]
    Validation { field: String, message: String },

    #[error("job `{0}` not found")]
    JobNotFound(String),

    #[error("run `{0}` not found")]
    RunNotFound(String),

    #[error("job name `{0}` already exists")]
    DuplicateName(String),

    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),

    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("cron expression error: {0}")]
    Cron(String),

    #[error("invalid config: {0}")]
    Config(String),

    #[error("{0}")]
    Internal(String),
}

pub type CoreResult<T> = Result<T, CoreError>;
