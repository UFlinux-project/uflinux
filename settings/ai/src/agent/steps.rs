//! Per-request state shared by the coordinator and all specialists.
//! Never reuse a previous chat turn as evidence or as permission to act.
use super::Action;
use anyhow::{Result, ensure};
use rig::message::{Message, ToolResultContent, UserContent};
use std::collections::HashSet;
use uflinux_ai_client::tools::Domain;

pub(super) const LIMIT: usize = 10;
type Key = (&'static str, String, String, String);

#[derive(Default)]
pub(super) struct Steps {
    reads: HashSet<Key>,
    changes: HashSet<Key>,
    pub completed: usize,
    pub accepted: usize,
}

// A successful change invalidates earlier observations. A repeated action
// (including one whose reply was lost) must never be replayed automatically.
impl Steps {
    pub fn reserve(&mut self, domain: &Domain, a: &Action) -> Result<()> {
        let read = domain.reads.contains(&a.operation.as_str());
        // Never show an empty approval dialog when a model uses a setting's
        // write operation to try to inspect the current value.
        if !read && a.target.trim().is_empty() {
            let needs_target = match domain.name {
                "audio" | "pointing" | "files" => true,
                "settings" => a.operation != "toggle-mute",
                "appearance" => a.operation != "reset-tiling",
                "capture" => !matches!(a.operation.as_str(), "open" | "reset" | "stop"),
                _ => false,
            };
            ensure!(
                !needs_target,
                "Missing target for a change. To verify a setting use status or settings inspect."
            );
        }
        // Ignore fields the tool itself ignores. This prevents a model from
        // varying a redundant argument and counting it as new progress.
        let target = match (domain.name, a.operation.as_str()) {
            (_, "status")
            | ("diagnostics", _)
            | ("audio", "devices")
            | ("settings", "display-modes" | "pages" | "toggle-mute")
            | ("capture", "open" | "reset" | "stop") => "",
            _ => a.target.trim(),
        };
        let value = match (domain.name, a.operation.as_str()) {
            ("audio", "volume" | "microphone-volume") => &a.value,
            ("settings", "display-modes") if matches!(a.value.as_str(), "current" | "analyze") => {
                &a.value
            }
            (
                "settings",
                "dim-after" | "display-off-after" | "suspend-after" | "set-brightness"
                | "propose-resolution",
            )
            | ("network", "auto-connect")
            | ("appearance", "wallpaper")
            | ("desktop", "move-to-workspace")
            | ("software", "install-flatpak")
            | ("pointing" | "browser" | "files", _) => &a.value,
            _ => "",
        };
        let key = (
            domain.name,
            a.operation.clone(),
            target.to_owned(),
            value.to_owned(),
        );
        if read {
            ensure!(
                self.reads.insert(key),
                "Already checked. Use the existing result and continue with the next part or finish."
            );
        } else {
            ensure!(
                self.changes.insert(key),
                "Duplicate change blocked. Do not retry it. Check the result or finish."
            );
        }
        Ok(())
    }

    pub fn record(&mut self, change: bool) {
        self.completed += 1;
        if change {
            self.accepted += 1;
            self.reads.clear();
        }
    }
}

#[derive(Default)]
pub(super) struct Progress {
    last: usize,
    stalled: usize,
}

impl Progress {
    // Includes invalid model calls and specialist turns that made no progress.
    pub fn can_continue(&mut self, completed: usize) -> bool {
        self.stalled = if completed > self.last {
            0
        } else {
            self.stalled + 1
        };
        self.last = completed;
        self.stalled < 2
    }
}

// Preserve call/result pairs and provider metadata. On a small local context,
// retain the most recent observations first. Never splice partial UTF-8.
pub(super) fn compact(history: &mut [Message], mut remaining: usize) {
    for msg in history.iter_mut().rev() {
        let Message::User { content } = msg else {
            continue;
        };
        for part in content.iter_mut().rev() {
            let UserContent::ToolResult(result) = part else {
                continue;
            };
            for block in &mut result.content {
                let text = match block {
                    ToolResultContent::Text(t) => &t.text,
                    ToolResultContent::Json { value } => &value.to_string(),
                    _ => continue,
                };
                let bytes = text.len();
                if bytes > remaining {
                    let end = text.floor_char_boundary(remaining);
                    *block = ToolResultContent::text(format!("{} [truncated]", &text[..end]));
                }
                remaining = remaining.saturating_sub(bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uflinux_ai_client::tools::DOMAINS;

    #[test]
    fn incomplete_writes_are_rejected_before_authorization() {
        let capture = DOMAINS.iter().find(|d| d.name == "capture").unwrap();
        let mut steps = Steps::default();
        for (op, valid) in [
            ("status", true),
            ("format", false),
            ("record", false),
            ("open", true),
        ] {
            let action = Action {
                operation: op.into(),
                ..Default::default()
            };
            assert_eq!(steps.reserve(capture, &action).is_ok(), valid);
        }
    }

    #[test]
    fn small_context_keeps_newest_result_and_call_pairing() {
        use rig::message::{CallId, ToolName};
        let call = |id: &str, text: &str| {
            Message::tool_result(
                CallId::from_wire(id),
                ToolName::new("delegate").unwrap(),
                text,
            )
        };
        let mut messages = [
            Message::user("question"),
            call("a", "Aé☀️"),
            call("b", "later"),
        ];
        compact(&mut messages, 7);
        let older = messages[1].results().next().unwrap();
        assert_eq!(older.call, CallId::from_wire("a"));
        assert_eq!(older.content[0].as_text(), Some("A [truncated]"));
        let latest = messages[2].results().next().unwrap();
        assert_eq!(latest.content[0].as_text(), Some("later"));
        assert_eq!(messages[0], Message::user("question"));
    }

    #[test]
    fn read_change_read_and_no_replay() {
        let audio = DOMAINS.iter().find(|d| d.name == "audio").unwrap();
        let mut steps = Steps::default();
        let status = Action {
            operation: "status".into(),
            ..Default::default()
        };
        let mut volume = Action {
            operation: "volume".into(),
            target: "33".into(),
            ..Default::default()
        };
        steps.reserve(audio, &status).unwrap();
        steps.record(false);
        assert!(steps.reserve(audio, &status).is_err());
        steps.reserve(audio, &volume).unwrap();
        steps.record(true);
        steps.reserve(audio, &status).unwrap();
        volume.value = "33".into();
        crate::tools::normalize("audio", &mut volume).unwrap();
        assert!(steps.reserve(audio, &volume).is_err());
        volume.target = "55".into();
        steps.reserve(audio, &volume).unwrap();
        assert!(steps.reserve(audio, &volume).is_err());
        assert_eq!(steps.accepted, 1);
    }

    #[test]
    fn one_repair_is_allowed_but_stalls_terminate() {
        let mut progress = Progress::default();
        assert!(progress.can_continue(0));
        assert!(progress.can_continue(2));
        assert!(progress.can_continue(2));
        assert!(!progress.can_continue(2));
    }
}
