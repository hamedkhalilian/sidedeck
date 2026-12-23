//! sidedeck-cli: the side of SideDeck that other programs talk to.
use sidedeck::store::{now, user_home, Store};
use sidedeck::{hook, mcp, setup, when};
use std::io::{self, Read};
use std::path::PathBuf;

const HELP: &str = "sidedeck-cli
  add <text>            e.g. sidedeck-cli add 14:00 check the backup
  list                  open tasks
  done <id>             finish a task
  setup [--apply]       connect the Claude apps (without --apply: only show)
  setup --wsl <file> [--apply]
                        same for Claude Code inside WSL; <file> is its settings.json
  mcp                   used by the Claude app
  hook                  used by Claude Code";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    if cmd == "hook" {
        // Whatever goes wrong here must not reach the Claude Code session.
        let mut b = vec![];
        let _ = io::stdin().read_to_end(&mut b);
        if let (Ok(s), Ok(e)) = (Store::open_default(), serde_json::from_slice(&b)) {
            let _ = hook::handle(&s, &e);
        }
        return;
    }
    if let Err(e) = run(cmd, &args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(cmd: &str, args: &[String]) -> Result<(), String> {
    let io = |e: io::Error| e.to_string();
    match cmd {
        "mcp" => mcp::serve(&Store::open_default().map_err(io)?, io::stdin().lock(), io::stdout().lock()).map_err(io),
        "add" => {
            let (title, due) = when::split_when(&args[1..].join(" "), now());
            let t = Store::open_default().map_err(io)?.add_task(&title, "", due, "").map_err(io)?;
            println!("{}  {}  {}", t.id, t.due.map_or("no time".into(), |d| d.format("%a %d.%m. %H:%M").to_string()), t.title);
            Ok(())
        }
        "list" => {
            let (mut v, broken) = Store::open_default().map_err(io)?.all::<sidedeck::store::Task>().map_err(io)?;
            v.retain(|t| !t.done);
            v.sort_by_key(|t| (t.due.is_none(), t.due));
            for t in v {
                println!("{}  {}  {}", t.id, t.due.map_or("no time".into(), |d| d.format("%a %d.%m. %H:%M").to_string()), t.title);
            }
            for b in broken { eprintln!("unreadable: {b}") }
            Ok(())
        }
        "done" => {
            let t = Store::open_default().map_err(io)?.finish_task(args.get(1).ok_or("which id?")?, true).map_err(io)?;
            println!("done: {}", t.title);
            Ok(())
        }
        "setup" => connect(args),
        _ => { println!("{HELP}"); Ok(()) }
    }
}

fn connect(args: &[String]) -> Result<(), String> {
    let apply = args.iter().any(|a| a == "--apply");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string();
    let mut failed = false;
    let mut report = |what: &str, path: PathBuf, r: Result<bool, String>| match r {
        Ok(true) => println!("{} {what}\n    {}", if apply { "changed:" } else { "would change:" }, path.display()),
        Ok(false) => println!("already connected: {what}\n    {}", path.display()),
        Err(e) => { failed = true; println!("FAILED: {what}\n    {e}") }
    };
    if let Some(i) = args.iter().position(|a| a == "--wsl") {
        let p = PathBuf::from(args.get(i + 1).filter(|a| !a.starts_with("--")).ok_or("--wsl needs the path of settings.json")?);
        report("Claude Code in WSL", p.clone(), setup::change(&p, apply, |c| setup::add_hooks(c, &setup::wsl_path(&exe))));
    } else {
        let dir = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
        let found = setup::desktop_configs(&dir("APPDATA"), &dir("LOCALAPPDATA"));
        if found.is_empty() { println!("Claude desktop app: no settings folder found") }
        for p in found {
            report("Claude desktop app (tools for chats)", p.clone(), setup::change(&p, apply, |c| setup::add_server(c, &exe)));
        }
        let p = user_home().map_err(|e| e.to_string())?.join(".claude").join("settings.json");
        report("Claude Code on Windows (automatic status)", p.clone(), setup::change(&p, apply, |c| setup::add_hooks(c, &exe)));
        #[cfg(windows)]
        autostart(apply)?;
    }
    if !apply { println!("\nNothing was changed. Add --apply to do it.") }
    if failed { Err("some steps failed".into()) } else { Ok(()) }
}

/// Start the sidebar at sign-in (this user only).
#[cfg(windows)]
fn autostart(apply: bool) -> Result<(), String> {
    let gui = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("sidedeck.exe");
    if apply {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .and_then(|(k, _)| k.set_value("SideDeck", &format!("\"{}\"", gui.display())))
            .map_err(|e| e.to_string())?;
    }
    println!("{} start the sidebar at sign-in\n    {}", if apply { "changed:" } else { "would change:" }, gui.display());
    Ok(())
}
