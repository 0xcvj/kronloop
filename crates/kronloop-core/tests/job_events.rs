use kronloop_core::audit::event::AuditContext;
use kronloop_core::audit::job_events;
use kronloop_core::audit::sink::InMemoryAuditSink;

#[test]
fn emit_job_create_records_event() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "test".into(),
    };
    job_events::emit_job_create(&backing, "job-id-1", "post-1620", &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_create");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["extra"]["name"], "post-1620");
    assert_eq!(detail["job_id"], "job-id-1");
    assert_eq!(detail["cli_agent"], "test");
}

#[test]
fn emit_job_update_records_changed_fields() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "claude-code".into(),
    };
    job_events::emit_job_update(&backing, "job-id-2", &["schedule", "enabled"], &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_update");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["job_id"], "job-id-2");
    assert_eq!(detail["cli_agent"], "claude-code");
    assert!(detail["extra"]["fields"].is_array());
}

#[test]
fn emit_job_enable_records_event() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "claude-code".into(),
    };
    job_events::emit_job_enable(&backing, "job-id-3", &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_enable");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["job_id"], "job-id-3");
    assert_eq!(detail["cli_agent"], "claude-code");
}

#[test]
fn emit_job_disable_records_event() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "claude-code".into(),
    };
    job_events::emit_job_disable(&backing, "job-id-4", &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_disable");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["job_id"], "job-id-4");
}

#[test]
fn emit_job_delete_records_event() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "claude-code".into(),
    };
    job_events::emit_job_delete(&backing, "job-id-5", "old-job", &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_delete");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["extra"]["name"], "old-job");
    assert_eq!(detail["job_id"], "job-id-5");
}

#[test]
fn non_cli_context_omits_cli_agent() {
    let backing = InMemoryAuditSink::new();
    let ctx = AuditContext::Unknown;
    job_events::emit_job_create(&backing, "job-id-6", "some-job", &ctx);
    let events = backing.events();
    assert_eq!(events.len(), 1);
    let detail = events[0].detail.as_ref().unwrap();
    assert!(detail.get("cli_agent").is_none());
}

#[test]
fn emit_job_run_manual_records_event() {
    let sink = InMemoryAuditSink::new();
    let ctx = AuditContext::Cli {
        agent: "claude-code".into(),
    };
    job_events::emit_job_run_manual(&sink, "job-id-rn", "manual-fire", &ctx);
    let events = sink.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_run_manual");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["extra"]["name"], "manual-fire");
    assert_eq!(detail["job_id"], "job-id-rn");
    assert_eq!(detail["cli_agent"], "claude-code");
}
