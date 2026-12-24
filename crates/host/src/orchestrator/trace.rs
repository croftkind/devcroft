use devcroft_next_agent_runtime::{ToolCallKind, ToolCallStatus};
use serde::{Deserialize, Serialize};

const MAX_TOOL_OUTPUT_CHARS: usize = 4000;
const MAX_THOUGHT_CHARS: usize = 8000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnStep {
    Thought {
        id: String,
        text: String,
        started_at_ms: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        completed_at_ms: Option<i64>,
    },
    Commentary {
        id: String,
        text: String,
        started_at_ms: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        completed_at_ms: Option<i64>,
    },
    ToolCall {
        tool_call_id: String,
        kind: String,
        title: String,
        target: String,
        status: String,
        started_at_ms: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        completed_at_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        output: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnTrace {
    pub steps: Vec<TurnStep>,
    #[serde(skip)]
    next_id: usize,
}

impl TurnTrace {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot_json(&self) -> String {
        if self.steps.is_empty() {
            return String::new();
        }
        serde_json::to_string(&self.steps).unwrap_or_default()
    }

    fn close_open_narrative(&mut self, now: i64) {
        if let Some(
            TurnStep::Thought {
                completed_at_ms, ..
            }
            | TurnStep::Commentary {
                completed_at_ms, ..
            },
        ) = self.steps.last_mut()
            && completed_at_ms.is_none()
        {
            *completed_at_ms = Some(now);
        }
    }

    pub fn push_thought(&mut self, delta: &str, now: i64) {
        if delta.is_empty() {
            return;
        }
        if let Some(TurnStep::Thought {
            text,
            completed_at_ms: None,
            ..
        }) = self.steps.last_mut()
        {
            append_bounded(text, delta, MAX_THOUGHT_CHARS);
            return;
        }
        self.close_open_narrative(now);
        self.next_id += 1;
        let mut text = String::new();
        append_bounded(&mut text, delta, MAX_THOUGHT_CHARS);
        self.steps.push(TurnStep::Thought {
            id: format!("thought-{}", self.next_id),
            text,
            started_at_ms: now,
            completed_at_ms: None,
        });
    }

    pub fn push_text(&mut self, delta: &str, now: i64) {
        if delta.is_empty() {
            return;
        }
        if let Some(TurnStep::Commentary {
            text,
            completed_at_ms: None,
            ..
        }) = self.steps.last_mut()
        {
            text.push_str(delta);
            return;
        }
        self.close_open_narrative(now);
        let cleaned = delta.trim_start_matches('\n');
        if cleaned.is_empty() {
            return;
        }
        self.next_id += 1;
        self.steps.push(TurnStep::Commentary {
            id: format!("commentary-{}", self.next_id),
            text: cleaned.to_owned(),
            started_at_ms: now,
            completed_at_ms: None,
        });
    }

    pub fn tool_started(
        &mut self,
        tool_call_id: String,
        kind: ToolCallKind,
        title: String,
        target: String,
        now: i64,
    ) {
        self.close_open_narrative(now);
        if let Some(TurnStep::ToolCall {
            kind: k,
            title: t,
            target: tgt,
            status,
            ..
        }) = self.steps.iter_mut().rev().find(|step| {
            matches!(step, TurnStep::ToolCall { tool_call_id: id, .. } if id == &tool_call_id)
        }) {
            *k = kind.as_str().to_owned();
            if !title.is_empty() {
                *t = title;
            }
            if !target.is_empty() {
                *tgt = target;
            }
            *status = ToolCallStatus::Running.as_str().to_owned();
            return;
        }
        self.steps.push(TurnStep::ToolCall {
            tool_call_id,
            kind: kind.as_str().to_owned(),
            title,
            target,
            status: ToolCallStatus::Running.as_str().to_owned(),
            started_at_ms: now,
            completed_at_ms: None,
            exit_code: None,
            output: String::new(),
        });
    }

    pub fn tool_updated(
        &mut self,
        tool_call_id: &str,
        title: Option<String>,
        target: Option<String>,
        detail: Option<String>,
    ) {
        if let Some(TurnStep::ToolCall {
            title: cur_title,
            target: cur_target,
            output,
            ..
        }) = self.steps.iter_mut().rev().find(|step| {
            matches!(step, TurnStep::ToolCall { tool_call_id: id, .. } if id == tool_call_id)
        }) {
            if let Some(t) = title.filter(|s| !s.is_empty()) {
                *cur_title = t;
            }
            if let Some(t) = target.filter(|s| !s.is_empty()) {
                *cur_target = t;
            }
            if let Some(d) = detail.filter(|s| !s.is_empty()) {
                *output = truncate_chars(&d, MAX_TOOL_OUTPUT_CHARS);
            }
        }
    }

    pub fn tool_finished(
        &mut self,
        tool_call_id: &str,
        status: ToolCallStatus,
        exit_code: Option<i64>,
        output: String,
        now: i64,
    ) {
        if let Some(TurnStep::ToolCall {
            status: cur_status,
            completed_at_ms,
            exit_code: cur_exit,
            output: cur_output,
            ..
        }) = self.steps.iter_mut().rev().find(|step| {
            matches!(step, TurnStep::ToolCall { tool_call_id: id, .. } if id == tool_call_id)
        }) {
            *cur_status = status.as_str().to_owned();
            *completed_at_ms = Some(now);
            if exit_code.is_some() {
                *cur_exit = exit_code;
            }
            if !output.is_empty() {
                *cur_output = truncate_chars(&output, MAX_TOOL_OUTPUT_CHARS);
            }
        }
    }

    /// Finalizes accumulated steps for persistence alongside `final_text`.
    /// Removes a trailing `Commentary` step when it duplicates `final_text` so the
    /// reply body is not repeated inside the collapsed work trace.
    pub fn finalize_for_settlement(&mut self, final_text: &str, now: i64) -> Vec<TurnStep> {
        for step in &mut self.steps {
            match step {
                TurnStep::Thought {
                    completed_at_ms, ..
                }
                | TurnStep::Commentary {
                    completed_at_ms, ..
                } => {
                    if completed_at_ms.is_none() {
                        *completed_at_ms = Some(now);
                    }
                }
                TurnStep::ToolCall {
                    status,
                    completed_at_ms,
                    ..
                } => {
                    if status == "running" {
                        *status = "completed".to_owned();
                    }
                    if completed_at_ms.is_none() {
                        *completed_at_ms = Some(now);
                    }
                }
            }
        }

        let trimmed_final = final_text.trim();
        if !trimmed_final.is_empty()
            && let Some(TurnStep::Commentary { text, .. }) = self.steps.last_mut()
        {
            let trimmed_step = text.trim();
            if trimmed_step == trimmed_final {
                self.steps.pop();
            } else if let Some(prefix) = trimmed_step.strip_suffix(trimmed_final) {
                let prefix = prefix.trim();
                if prefix.is_empty() {
                    self.steps.pop();
                } else {
                    *text = prefix.to_owned();
                }
            }
        }

        self.steps.retain(|step| match step {
            TurnStep::Thought { text, .. } | TurnStep::Commentary { text, .. } => {
                !text.trim().is_empty()
            }
            TurnStep::ToolCall { .. } => true,
        });

        std::mem::take(&mut self.steps)
    }
}

fn append_bounded(target: &mut String, delta: &str, max_chars: usize) {
    let cur = target.chars().count();
    if cur >= max_chars {
        return;
    }
    let remaining = max_chars - cur;
    for ch in delta.chars().take(remaining) {
        target.push(ch);
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_commentary_and_tools_and_strips_final_answer() {
        let mut trace = TurnTrace::new();
        trace.push_thought("Checking repo layout", 100);
        trace.push_text("Inspecting workspace files.", 110);
        trace.tool_started(
            "tc-1".into(),
            ToolCallKind::Read,
            "Read Cargo.toml".into(),
            "Cargo.toml".into(),
            120,
        );
        trace.tool_finished("tc-1", ToolCallStatus::Completed, None, "ok".into(), 150);
        trace.push_text("\n\nAll done! Updated Cargo.toml.", 160);

        let steps = trace.finalize_for_settlement("All done! Updated Cargo.toml.", 200);
        assert_eq!(steps.len(), 3);
        assert!(
            matches!(&steps[0], TurnStep::Thought { text, .. } if text == "Checking repo layout")
        );
        assert!(
            matches!(&steps[1], TurnStep::Commentary { text, .. } if text == "Inspecting workspace files.")
        );
        assert!(
            matches!(&steps[2], TurnStep::ToolCall { tool_call_id, status, .. } if tool_call_id == "tc-1" && status == "completed")
        );
    }
}
