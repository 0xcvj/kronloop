use super::Kronbot;
use crate::{paths::Dirs, CoreResult};

fn description(b: &Kronbot) -> &str {
    if b.role.is_empty() {
        &b.name
    } else {
        &b.role
    }
}

fn body(b: &Kronbot) -> String {
    let mut text = b.instructions.clone();
    if !b.working_style.is_empty() {
        text.push_str("\n\n## Working style\n\n");
        text.push_str(&b.working_style);
    }
    text
}

pub fn render_agent_md(b: &Kronbot) -> String {
    let mut text = format!("---\nname: {}\ndescription: {}\n", b.slug, description(b));
    if let Some(model) = &b.default_model {
        text.push_str(&format!("model: {model}\n"));
    }
    if let Some(tools) = &b.default_tools {
        text.push_str(&format!("tools: {}\n", tools.join(", ")));
    }
    text.push_str("---\n\n");
    text.push_str(&body(b));
    text
}

pub fn agents_json(b: &Kronbot) -> serde_json::Value {
    let mut agent = serde_json::json!({"description":description(b), "prompt":body(b)});
    if let Some(model) = &b.default_model {
        agent["model"] = serde_json::json!(model);
    }
    if let Some(tools) = &b.default_tools {
        agent["tools"] = serde_json::json!(tools);
    }
    serde_json::json!({&b.slug:agent})
}

pub fn write_agent_file(dirs: &Dirs, b: &Kronbot) -> CoreResult<()> {
    super::memory::safe_write(&dirs.kronbot_agent_path(&b.id), &render_agent_md(b))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kronbot::Kronbot;
    fn fixture() -> Kronbot {
        Kronbot {
            memory_layout: 1,
            quarantined_at: None,
            quarantine_reason: None,
            identity_hash: None,
            id: "test-id".into(),
            name: "Writer".into(),
            slug: "writer".into(),
            role: "Write posts".into(),
            instructions: "Be clear.".into(),
            working_style: "Be brief.".into(),
            avatar_color: "#CC3300".into(),
            default_runtime: None,
            default_model: Some("haiku".into()),
            default_tools: Some(vec!["Read".into(), "Bash".into()]),
            default_secret_keys: vec![],
            default_cwd: None,
            memory_enabled: true,
            memory_char_limit: 4000,
            deleted_at: None,
            created_at: 1,
            updated_at: 1,
        }
    }
    #[test]
    fn agent_md_golden() {
        assert_eq!(render_agent_md(&fixture()), "---\nname: writer\ndescription: Write posts\nmodel: haiku\ntools: Read, Bash\n---\n\nBe clear.\n\n## Working style\n\nBe brief.");
    }
    #[test]
    fn agent_md_omits_empty_working_style() {
        let mut b = fixture();
        b.working_style.clear();
        b.role.clear();
        b.default_model = None;
        b.default_tools = None;
        assert_eq!(
            render_agent_md(&b),
            "---\nname: writer\ndescription: Writer\n---\n\nBe clear."
        );
    }
    #[test]
    fn agents_json_shape() {
        assert_eq!(
            agents_json(&fixture()),
            serde_json::json!({"writer":{
                "description":"Write posts", "prompt":"Be clear.\n\n## Working style\n\nBe brief.",
                "model":"haiku", "tools":["Read","Bash"]
            }})
        );
        let mut b = fixture();
        b.default_model = None;
        b.default_tools = None;
        let j = agents_json(&b);
        assert!(j["writer"].get("model").is_none());
        assert!(j["writer"].get("tools").is_none());
    }
}
