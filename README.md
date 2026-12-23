# SideDeck

A to-do sidebar for Windows 11. Claude chats can add tasks and reminders to it, and it shows what each chat is doing.

<img src="docs/sidebar.png" alt="The sidebar: one chat needs an answer, one works, one is done; below, tasks sorted by time" width="300">

The full guide, with an explanation of how it works, is in [docs/sidedeck-guide.pdf](docs/sidedeck-guide.pdf) (source: [docs/sidedeck-guide.tex](docs/sidedeck-guide.tex)).

SideDeck is an independent project. It is not made or endorsed by Anthropic.

| Program | Job |
|---|---|
| `sidedeck.exe` | the window at the right edge of the screen |
| `sidedeck-cli.exe` | what chats and Claude Code talk to; also usable by hand |

Data: `C:\Users\<you>\SideDeck\` (`tasks\*.json`, `chats\*.json`). SideDeck itself sends nothing over the network. A chat that lists your tasks does read them, like anything else you show it.

## Install

There are no ready-made programs yet. You need [Rust](https://rustup.rs) 1.89 or newer.

1. In PowerShell, in the folder of this repository, build and copy both programs to a folder that will not move:

       cargo build --release
       New-Item -ItemType Directory -Force $HOME\SideDeckApp
       Copy-Item target\release\sidedeck.exe, target\release\sidedeck-cli.exe $HOME\SideDeckApp

2. See what setup would change:

       cd $HOME\SideDeckApp
       .\sidedeck-cli.exe setup

3. Quit the Claude app completely (tray icon, Quit), then:

       .\sidedeck-cli.exe setup --apply
       Start-Process .\sidedeck.exe

4. Start the Claude app again.

Setup makes three changes: it registers the tools with the Claude desktop app, adds hooks to Claude Code on Windows, and starts the sidebar at sign-in. Each Claude settings file is first copied to `<name>.sidedeck-bak`. A settings file that is not valid JSON is left untouched.

**Claude Code inside WSL** has its own settings. Put in your distribution (`wsl -l`) and your Linux user name:

    .\sidedeck-cli.exe setup --wsl \\wsl.localhost\Ubuntu\home\<you>\.claude\settings.json --apply

## Test

1. `.\sidedeck-cli.exe add +1m test`: after a minute a Windows notification must appear and the task turns red.
   No notification? Check Settings > System > Notifications, and Do not disturb.
2. In a new chat in the Claude app: "Remind me at 14:00 to check the backup."
3. Start Claude Code and send any prompt: a card must appear. If not, type `/hooks` there and update Claude Code.

## Update

**Quit the Claude app first.** It runs `sidedeck-cli.exe` as its connector. If that program is stopped while the app is open, the app reports "Server disconnected" and chats lose the SideDeck tools.

1. Quit the Claude app completely: tray icon, Quit. Closing the window is not enough.
2. In the folder of this repository:

       git pull
       cargo build --release
       Get-Process sidedeck, sidedeck-cli -ErrorAction SilentlyContinue | Stop-Process
       Copy-Item target\release\sidedeck.exe, target\release\sidedeck-cli.exe $HOME\SideDeckApp -Force
       Start-Process $HOME\SideDeckApp\sidedeck.exe

3. `Get-Process sidedeck` must list the program.
4. Start the Claude app again. It starts the connector itself.

Your tasks are safe: they are in another folder, which an update does not touch. There is no need to run setup again if the program folder stays the same.

## Quick add

`14:00 check the backup` · `call the bank tomorrow 9:00` · `+30m tea` · `buy lamps`

A plain time that has already passed today means tomorrow. A bare "2" is not taken as a time.

## What it cannot do

- Reminders ring only while the sidebar runs. A missed one rings when it starts again, or when the PC wakes up.
- Claude Code reports by itself. A normal chat shows only what it reports through the tool, so it can forget.
- "silent" means: said "working", but no news for 20 minutes.
- Cards disappear 24 hours after their last news.
- A Claude Code session gets a card at its first prompt, not when it is only opened. The first 120 characters of a prompt are saved on the card.
- `C:\Users\<you>\SideDeck\sidebar.log` says when the sidebar started and why it closed. "started" with no closing line after it means it was stopped from outside.

## Development

    cargo test

The tests also run on Linux, but file locking behaves differently on Windows, so the automatic tests run there.

## Remove

Delete `sidedeck` from `claude_desktop_config.json` and the `sidedeck-cli` hooks from `.claude\settings.json`, delete the value `SideDeck` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, then the two folders.

## License

[MIT](LICENSE). The libraries it uses keep their own licenses.
