pub mod agent;
pub mod invocation;
pub mod memory;
mod repo;
pub use repo::IdentityRevision;

fn default_memory_layout() -> i64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct Kronbot {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub role: String,
    pub instructions: String,
    pub working_style: String,
    pub avatar_color: String,
    #[sqlx(json(nullable))]
    pub default_runtime: Option<crate::runtime::RuntimeSpec>,
    pub default_model: Option<String>,
    #[sqlx(json(nullable))]
    pub default_tools: Option<Vec<String>>,
    #[sqlx(json)]
    pub default_secret_keys: Vec<String>,
    pub default_cwd: Option<String>,
    pub memory_enabled: bool,
    pub memory_char_limit: i64,
    #[serde(default = "default_memory_layout")]
    pub memory_layout: i64,
    pub quarantined_at: Option<i64>,
    pub quarantine_reason: Option<String>,
    pub identity_hash: Option<String>,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NewKronbot {
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub working_style: String,
    pub default_runtime: Option<crate::runtime::RuntimeSpec>,
    pub default_model: Option<String>,
    pub default_tools: Option<Vec<String>>,
    #[serde(default)]
    pub default_secret_keys: Vec<String>,
    pub default_cwd: Option<String>,
    pub memory_enabled: Option<bool>,
    pub memory_char_limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct KronbotPatch {
    pub name: Option<String>,
    pub role: Option<String>,
    pub instructions: Option<String>,
    pub working_style: Option<String>,
    pub avatar_color: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::job::double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_runtime: Option<Option<crate::runtime::RuntimeSpec>>,
    #[serde(
        default,
        deserialize_with = "crate::job::double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::job::double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_tools: Option<Option<Vec<String>>>,
    pub default_secret_keys: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "crate::job::double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_cwd: Option<Option<String>>,
    pub memory_enabled: Option<bool>,
    pub memory_char_limit: Option<i64>,
}

pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    if slug.is_empty() {
        "kronbot".into()
    } else {
        slug
    }
}

pub fn avatar_color_for(slug: &str) -> &'static str {
    use sha2::{Digest, Sha256};
    const PALETTE: [&str; 8] = [
        "#CC3300", "#2E4A6E", "#3F7A55", "#8A5A00", "#6B3FA0", "#00707A", "#A0306B", "#4A4A4A",
    ];
    PALETTE[Sha256::digest(slug.as_bytes())[0] as usize % 8]
}

fn validate(name: &str, memory_char_limit: i64) -> crate::CoreResult<()> {
    if name.trim().is_empty() || name.chars().count() > 60 {
        return Err(crate::CoreError::Validation {
            field: "name".into(),
            message: "must contain 1–60 characters".into(),
        });
    }
    if !(500..=20000).contains(&memory_char_limit) {
        return Err(crate::CoreError::Validation {
            field: "memory_char_limit".into(),
            message: "must be between 500 and 20000".into(),
        });
    }
    Ok(())
}
