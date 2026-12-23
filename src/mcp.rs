//! MCP server over stdin/stdout: how a Claude chat calls SideDeck.
//!
//! The protocol is JSON-RPC 2.0, one message per line. The app starts us, asks
//! `initialize`, then `tools/list` (what can you do?) and `tools/call` (do it).
//! Chats can add, change and finish tasks. They cannot delete: that is only
//! possible by hand in the sidebar.
use crate::store::{chat_id, now, one_line, Chat, State, Store, Task};
use crate::when::parse_when;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub fn serve(store: &Store, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(m) => answer(store, &m),
            Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":e.to_string()}})),
        };
        if let Some(r) = reply {
            writeln!(output, "{r}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn answer(store: &Store, m: &Value) -> Option<Value> {
    let id = m.get("id")?.clone(); // no id = notification: never answered
    let p = &m["params"];
    let result = match m["method"].as_str()? {
        "initialize" => {
            let want = p["protocolVersion"].as_str().unwrap_or("");
            json!({
                "protocolVersion": VERSIONS.iter().find(|v| **v == want).unwrap_or(&VERSIONS[0]),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "sidedeck", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "The user's to-do sidebar with reminders, on their PC. Use todo_add when they want to be reminded of or remember to do something. Use chat_status to show on the sidebar what this chat is doing."
            })
        }
        "ping" => json!({}),
        "tools/list" => tools(),
        "tools/call" => {
            let (text, is_error) = match call(store, p["name"].as_str().unwrap_or(""), &p["arguments"]) {
                Ok(t) => (t, false),
                Err(t) => (t, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        other => return Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":format!("unknown method {other}")}})),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn tools() -> Value {
    let text = |d: &str| json!({"type":"string","description":d});
    let tool = |name: &str, d: &str, props: Value, required: Value, read_only: bool| json!({
        "name": name, "description": d,
        "inputSchema": {"type":"object","properties":props,"required":required},
        "annotations": {"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":false}
    });
    let when = "Local time on the user's PC: '14:00' (next time it is 14:00), '2pm', 'tomorrow 9:00', '2027-01-05 14:00', '+30m', '+2h'.";
    json!({"tools": [
        tool("todo_add", "Add a task to the user's sidebar. With 'at', a Windows notification appears at that time. The answer states the exact date and time that was set.",
            json!({"title": text("Short task, in the user's language"), "at": text(when), "note": text("Optional details or a link"), "chat": text("Title of this chat, so they see where the task came from")}),
            json!(["title"]), false),
        tool("todo_list", "List open tasks with their ids, and the current local time.",
            json!({"include_done": {"type":"boolean","description":"Also list finished tasks"}}), json!([]), true),
        tool("todo_update", "Change a task: finish or reopen it, or change its title, note or time. Only the given fields change.",
            json!({"id": text("Id from todo_add or todo_list"), "done": {"type":"boolean"}, "title": text("New title"), "note": text("New note"), "at": text(&format!("{when} 'none' removes the time."))}),
            json!(["id"]), false),
        tool("chat_status", "Show or update this chat's card on the sidebar. Use exactly the same 'chat' title every time.",
            json!({"chat": text("Short, stable title of this chat"),
                   "state": {"type":"string","enum":["working","waiting","done","error","idle","ended"],"description":"waiting = needs an answer from the user; ended = remove the card"},
                   "detail": text("One line: what is happening now, or the result")}),
            json!(["chat","state"]), false),
        tool("chat_list", "List the chats on the sidebar with their state and when each was last heard from.", json!({}), json!([]), true),
    ]})
}

fn line(t: &Task) -> String {
    let due = t.due.map_or("no time".into(), |d| d.format("%a %Y-%m-%d %H:%M").to_string());
    let done = if t.done { " [done]" } else { "" };
    let note = if t.note.is_empty() { String::new() } else { format!(" | note: {}", t.note) };
    format!("{} | {due}{done} | {}{note}", t.id, t.title)
}

fn call(store: &Store, name: &str, a: &Value) -> Result<String, String> {
    let s = |k: &str| a[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let need = |k: &str| s(k).ok_or(format!("'{k}' is missing"));
    let io = |e: io::Error| e.to_string();
    match name {
        "todo_add" => {
            let due = s("at").map(|w| parse_when(w, now())).transpose()?;
            let t = store.add_task(need("title")?, s("note").unwrap_or(""), due, s("chat").unwrap_or("")).map_err(io)?;
            Ok(format!("Added: {}\n{}", line(&t), if t.due.is_some() {
                "A reminder rings then if the SideDeck sidebar is running." } else { "No reminder time is set." }))
        }
        "todo_list" => {
            let all = a["include_done"].as_bool().unwrap_or(false);
            let (mut v, broken) = store.all::<Task>().map_err(io)?;
            v.retain(|t| all || !t.done);
            v.sort_by_key(|t| (t.due.is_none(), t.due, t.created));
            let mut out = format!("Now: {}\n", now().format("%a %Y-%m-%d %H:%M"));
            out += &if v.is_empty() { "No tasks.".into() } else { v.iter().map(line).collect::<Vec<_>>().join("\n") };
            if !broken.is_empty() {
                out += &format!("\nUnreadable files: {}", broken.join(", "));
            }
            Ok(out)
        }
        "todo_update" => {
            // Check everything before changing anything.
            let due = match s("at") {
                None => None,
                Some("none") => Some(None),
                Some(w) => Some(Some(parse_when(w, now())?)),
            };
            let t = store.update(need("id")?, |t: &mut Task| {
                if let Some(x) = s("title") { t.title = one_line(x, 300) }
                if let Some(x) = a["note"].as_str() { t.note = x.trim().into() }
                if let Some(d) = due { t.due = d }
                if let Some(d) = a["done"].as_bool() {
                    t.done = d;
                    t.finished = d.then(now);
                }
            }).map_err(io)?;
            Ok(format!("Now: {}", line(&t)))
        }
        "chat_status" => {
            let title = one_line(need("chat")?, 80);
            let state: State = serde_json::from_value(a["state"].clone())
                .map_err(|_| "'state' must be working, waiting, done, error, idle or ended".to_string())?;
            store.upsert_chat(&chat_id(&title), |old| Some(Chat {
                id: String::new(), title: title.clone(), state,
                detail: s("detail").map(|d| one_line(d, 160)).or(old.map(|o| o.detail)).unwrap_or_default(),
                source: "chat".into(), updated: None,
            })).map_err(io)?;
            Ok(format!("Sidebar shows '{title}' as {}.", a["state"].as_str().unwrap()))
        }
        "chat_list" => {
            let n = now();
            let mut v = store.all::<Chat>().map_err(io)?.0;
            v.retain(|c| c.visible(n));
            v.sort_by_key(|c| std::cmp::Reverse(c.updated));
            if v.is_empty() { return Ok("No chats have reported.".into()) }
            Ok(v.iter().map(|c| format!("{} | {} | {} | last heard {} min ago{}", c.title,
                serde_json::to_value(c.state).unwrap().as_str().unwrap(), c.detail, c.minutes_silent(n),
                if c.stale(n) { " (may have stopped)" } else { "" })).collect::<Vec<_>>().join("\n"))
        }
        _ => Err(format!("unknown tool '{name}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp;

    #[test]
    fn a_conversation() {
        let s = temp("mcp");
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}).to_string(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"todo_add","arguments":{"title":"check","at":"+2h"}}}).to_string(),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"todo_add","arguments":{"title":"check","at":"2"}}}).to_string(),
            "garbage".into(),
            json!({"jsonrpc":"2.0","id":5,"method":"resources/list"}).to_string(),
        ].join("\n");
        let mut out = vec![];
        serve(&s, input.as_bytes(), &mut out).unwrap();
        let r: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(r.len(), 6);
        assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r[1]["result"]["tools"].as_array().unwrap().len(), 5);
        assert_eq!(r[2]["result"]["isError"], false);
        assert_eq!(r[3]["result"]["isError"], true); // ambiguous time: refused
        assert_eq!(r[4]["error"]["code"], -32700);
        assert_eq!(r[5]["error"]["code"], -32601);
        assert_eq!(s.all::<Task>().unwrap().0.len(), 1);
    }

    #[test]
    fn update_and_status() {
        let s = temp("mcp2");
        let t = s.add_task("a", "", None, "").unwrap();
        call(&s, "todo_update", &json!({"id":t.id,"at":"+1h","done":true})).unwrap();
        let t2: Task = s.get(&t.id).unwrap().unwrap();
        assert!(t2.done && t2.due.is_some());
        assert!(call(&s, "todo_update", &json!({"id":"../x","done":true})).is_err());
        call(&s, "chat_status", &json!({"chat":"یادداشت کتاب","state":"working","detail":"c02"})).unwrap();
        call(&s, "chat_status", &json!({"chat":"یادداشت  کتاب","state":"done"})).unwrap();
        let c = s.all::<Chat>().unwrap().0;
        assert_eq!((c.len(), c[0].state, c[0].detail.as_str()), (1, State::Done, "c02"));
        assert!(call(&s, "chat_status", &json!({"chat":"x","state":"sleeping"})).is_err());
    }
}
