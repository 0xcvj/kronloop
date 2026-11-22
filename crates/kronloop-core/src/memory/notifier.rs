//! Owner notifications for memory events. Local reporting remains available
//! through health even when the notifier has no delivery target.

use crate::CoreResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    Reminder,
    Alert,
    Question,
    Proposal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyEvent {
    pub kind: NotifyKind,
    pub bot_id: Option<String>,
    pub text: String,
    pub dedupe_id: String,
}

pub trait Notifier: Send + Sync {
    fn notify(&self, event: &NotifyEvent) -> CoreResult<()>;
}

pub struct NoneNotifier;

impl Notifier for NoneNotifier {
    fn notify(&self, _event: &NotifyEvent) -> CoreResult<()> {
        Ok(())
    }
}

pub fn notifier_from_settings(_value: Option<&str>) -> Box<dyn Notifier> {
    Box::new(NoneNotifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_notifier_sends_nothing() {
        let event = NotifyEvent {
            kind: NotifyKind::Alert,
            bot_id: Some("bot".into()),
            text: "An alert".into(),
            dedupe_id: "alert-1".into(),
        };
        for value in [None, Some("none"), Some("unsupported")] {
            notifier_from_settings(value).notify(&event).unwrap();
        }
    }
}
