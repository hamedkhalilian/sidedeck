//! Connects SideDeck to the Claude apps. Without `--apply` it only shows what
//! it would change. Every file it changes is first copied to `<name>.sidedeck-bak`.
use serde_json::{json, Value};
use std::io;
use std::path::{Path, PathBuf};

const EVENTS: [&str; 9] = ["SessionStart", "UserPromptSubmit", "PostToolUse", "PostToolUseFailure",
    "Notification", "Stop", "StopFailure", "Interrupt", "SessionEnd"];

fn object<'a>(v: &'a mut Value, key: &str) -> Result<&'a mut Value, String> {
    let o = v.as_object_mut().ok_or("the file does not hold a JSON object")?;
    let e = o.entry(key).or_insert(json!({}));
    if e.is_object() { Ok(e) } else { Err(format!("'{key}' is not an object")) }
}

/// Claude Desktop: register the MCP server.
pub fn add_server(cfg: &mut Value, exe: &str) -> Result<(), String> {
    object(cfg, "mcpServers")?["sidedeck"] = json!({"command": exe, "args": ["mcp"]});
    Ok(())
}

/// Claude Code: call us on each event. Other hooks stay; running it twice
/// does not add a second copy.
pub fn add_hooks(cfg: &mut Value, exe: &str) -> Result<(), String> {
    let hooks = object(cfg, "hooks")?;
    for ev in EVENTS {
        let list = hooks.as_object_mut().unwrap().entry(ev).or_insert(json!([]))
            .as_array_mut().ok_or(format!("hooks.{ev} is not a list"))?;
        list.retain(|g| !g["hooks"].as_array().is_some_and(|h| h.len() == 1
            && h[0]["command"].as_str().is_some_and(|c| c.contains("sidedeck-cli"))));
        list.push(json!({"hooks": [{"type":"command","command":exe,"args":["hook"],"timeout":5}]}));
    }
    Ok(())
}

pub fn change(path: &Path, apply: bool, f: impl FnOnce(&mut Value) -> Result<(), String>) -> Result<bool, String> {
    let io = |e: io::Error| format!("{}: {e}", path.display());
    let old = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let text = old.as_deref().unwrap_or("").trim_start_matches('\u{feff}');
    let before: Value = if text.trim().is_empty() { json!({}) } else {
        // Never repair or overwrite a file we do not understand.
        serde_json::from_str(text).map_err(|e| format!("{}: not valid JSON, left untouched ({e})", path.display()))?
    };
    let mut after = before.clone();
    f(&mut after).map_err(|e| format!("{}: {e}", path.display()))?;
    if after == before {
        return Ok(false);
    }
    if apply {
        if let Some(t) = &old {
            let mut b = path.as_os_str().to_owned();
            b.push(".sidedeck-bak");
            let b = PathBuf::from(b);
            if !b.exists() {
                std::fs::write(&b, t).map_err(io)?; // keep the oldest: the true original
            }
        } else if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(&after).unwrap()).map_err(io)?;
    }
    Ok(true)
}

/// The desktop app may read its settings from one of two places: the normal
/// one, or a private copy when it was installed as a Windows package (MSIX).
pub fn desktop_configs(appdata: &Path, local: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![appdata.join("Claude")];
    if let Ok(rd) = std::fs::read_dir(local.join("Packages")) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("Claude_") {
                dirs.push(e.path().join("LocalCache").join("Roaming").join("Claude"));
            }
        }
    }
    dirs.into_iter().filter(|d| d.is_dir()).map(|d| d.join("claude_desktop_config.json")).collect()
}

/// C:\Users\x\a.exe -> /mnt/c/Users/x/a.exe
pub fn wsl_path(p: &str) -> String {
    match p.split_once(":\\") {
        Some((d, rest)) if d.len() == 1 => format!("/mnt/{}/{}", d.to_lowercase(), rest.replace('\\', "/")),
        _ => p.replace('\\', "/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp;

    #[test]
    fn keeps_everything_else() {
        let d = temp("setup").home;
        let p = d.join("settings.json");
        let mine = r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"beep"}]}]}}"#;
        std::fs::write(&p, mine).unwrap();
        assert!(change(&p, false, |c| add_hooks(c, "sidedeck-cli.exe")).unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), mine); // dry run
        change(&p, true, |c| add_hooks(c, "sidedeck-cli.exe")).unwrap();
        assert!(!change(&p, true, |c| add_hooks(c, "sidedeck-cli.exe")).unwrap()); // second run: nothing
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(d.join("settings.json.sidedeck-bak")).unwrap(), mine);
        std::fs::write(&p, "{ // comment\n}").unwrap();
        assert!(change(&p, true, |c| add_hooks(c, "x")).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ // comment\n}");
    }

    #[test]
    fn wsl() {
        assert_eq!(wsl_path(r"C:\Users\you\a.exe"), "/mnt/c/Users/you/a.exe");
    }
}
