//! Claude Code runs us on every event and sends a JSON description on stdin.
//! We translate the event into a state. Rule one: a hook must never disturb
//! the session, so we print nothing and the caller always exits with 0.
use crate::store::{one_line, Chat, State, Store};
use serde_json::Value;
use std::io;

pub fn handle(store: &Store, e: &Value) -> io::Result<()> {
    let s = |k: &str| e[k].as_str().unwrap_or("");
    let session: String = s("session_id").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(80).collect();
    if session.is_empty() {
        return Ok(());
    }
    let event = s("hook_event_name");
    let from_subagent = !s("agent_id").is_empty();

    store.upsert_chat(&format!("code-{session}"), |old| {
        let folder = s("cwd").trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
        // Scratch folders have random names, which say nothing: use the prompt.
        let nameless = folder.is_empty() || folder.starts_with("scratch-");
        let first = old.is_none();
        let mut c = old.unwrap_or(Chat {
            id: String::new(),
            title: if folder.is_empty() { "Claude Code".into() } else { folder.into() },
            state: State::Idle, detail: String::new(), source: "code".into(), updated: None,
        });
        let before = c.state;
        match event {
            "SessionStart" => {
                // The app reopens many old sessions at start. That is no news: no
                // card for a new one, no change for a known one. Only a card left
                // at "working" by a crash is corrected. After compaction, in the
                // middle of a turn, the event means nothing at all.
                if first || s("source") == "compact" || !matches!(before, State::Working | State::Waiting) { return None }
                c.state = State::Idle;
            }
            "UserPromptSubmit" => {
                c.state = State::Working;
                let prompt = one_line(s("prompt"), 120);
                // Turns that Claude Code starts by itself carry <tags>, not your words.
                if !prompt.is_empty() && !prompt.starts_with('<') {
                    if nameless && (c.title == "Claude Code" || c.title == folder) {
                        c.title = one_line(&prompt, 60);
                    }
                    c.detail = prompt;
                }
            }
            "PostToolUse" | "PostToolUseFailure" => {
                // A background helper may still use tools after the chat itself
                // has finished: it may clear "waiting" but not "done".
                if from_subagent && before != State::Waiting && before != State::Working { return None }
                // Heartbeat: nothing new to say more than once in 30 seconds.
                let recent = c.updated.is_some_and(|u| (crate::store::now() - u).num_seconds() < 30);
                if before == State::Working && recent && !first { return None }
                c.state = State::Working;
            }
            "Notification" => match s("notification_type") {
                "permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog" | "agent_needs_input" => c.state = State::Waiting,
                _ => return None,
            },
            "Stop" => c.state = State::Done,
            "StopFailure" => c.state = State::Error,
            "Interrupt" => c.state = State::Idle,
            "SessionEnd" => c.state = State::Ended,
            _ => return None,
        }
        Some(c)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp;
    use serde_json::json;

    #[test]
    fn a_whole_session() {
        let s = temp("hook");
        let go = |ev: &str, extra: Value| {
            let mut e = json!({"session_id":"ab-1","cwd":"C:\\Users\\you\\demo\\","hook_event_name":ev});
            e.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            handle(&s, &e).unwrap();
            s.get::<Chat>("code-ab-1").unwrap().unwrap()
        };
        handle(&s, &json!({"session_id":"ab-1","cwd":"x","hook_event_name":"SessionStart","source":"startup"})).unwrap();
        assert!(s.get::<Chat>("code-ab-1").unwrap().is_none()); // only opened: no card
        let c = go("UserPromptSubmit", json!({"prompt":"fix\n the jitter"}));
        assert_eq!((c.state, c.detail.as_str()), (State::Working, "fix the jitter"));
        assert_eq!(c.title, "demo");
        assert_eq!(go("UserPromptSubmit", json!({"prompt":"<task-notification>x"})).detail, "fix the jitter");
        assert_eq!(go("SessionStart", json!({"source":"compact"})).state, State::Working);
        assert_eq!(go("Notification", json!({"notification_type":"permission_prompt"})).state, State::Waiting);
        assert_eq!(go("PostToolUse", json!({})).state, State::Working);
        assert_eq!(go("Stop", json!({})).state, State::Done);
        assert_eq!(go("Notification", json!({"notification_type":"idle_prompt"})).state, State::Done);
        assert_eq!(go("PostToolUse", json!({"agent_id":"a"})).state, State::Done);
        assert_eq!(go("SessionStart", json!({"source":"resume"})).state, State::Done);
        assert_eq!(go("StopFailure", json!({})).state, State::Error);
        assert_eq!(go("SessionEnd", json!({})).state, State::Ended);
        handle(&s, &json!({"nonsense": 1})).unwrap();
    }

    #[test]
    fn scratch_folders_get_a_real_name() {
        let s = temp("scratch");
        let say = |p: &str| {
            handle(&s, &json!({"session_id":"z","cwd":"C:\\x\\scratch-2026-12-09-99124e","hook_event_name":"UserPromptSubmit","prompt":p})).unwrap();
            s.get::<Chat>("code-z").unwrap().unwrap()
        };
        assert_eq!(say("write the Q3 report").title, "write the Q3 report");
        let c = say("shorter please");
        assert_eq!((c.title.as_str(), c.detail.as_str()), ("write the Q3 report", "shorter please"));
    }
}
