//! The nightly memory test (spec §7.7): a set of questions with known
//! answers that shows whether a Kronbot still remembers, and that reverts a
//! sleep which made memory worse.
//!
//! Rust only. Where the design has a model answer or judge, this module
//! builds the fixed prompt text and grades the given answer text; the call
//! itself is made elsewhere. Nothing here takes a lock or starts a process,
//! test reads never record use events (spec §5.4), and layout 1 bots are
//! never touched.

pub mod grade;
pub mod import;
pub mod layer1;
pub mod layer2;
pub mod priming_check;
pub mod probes;
pub mod questions;
pub mod seed;

pub use grade::{grade_answer, Grade, RevertReason};
pub use import::{parse_question_file, render_question_file, DraftQuestion, ImportLine, Imported};
pub use layer1::{EvidenceState, Layer1Item, Layer1Report};
pub use layer2::{answer_prompt, judge_prompt, Layer2Report, Regression};
pub use priming_check::{PrimingCheckPlan, PrimingInvocation, PrimingResult, PrimingSummary};
pub use probes::{probe_questions, ProbeFail, ProbeKind, PROBE_QUESTIONS};
pub use questions::{key_terms, Category, NewQuestion, Origin, Phase, Question, Split};
pub use seed::{ConfirmItem, StaleReport};
