# Architecture

MagicRemoteBridge has two parts: an app on the TV that reads the remote, and a program on the PC that turns what it reads
into mouse and keyboard input. Both are in one file, `MagicRemoteBridge-Setup.exe`: it installs itself on the PC and carries
the TV app inside.

```
 TV                                          PC
┌──────────────────────────────┐            ┌──────────────────────────────────────────────────────────┐
│ app (web page)               │ encrypted  │ --service   SYSTEM, no desktop                           │
│  HDMI picture, remote,   ────┼─WebSocket──┼─► TVs, settings, status                                  │
│  messages, TV keyboard       │ TCP 41230  │      │ named pipe                                        │
│ background service           │            │      ▼                                                   │
│  Wake-on-LAN, Developer Mode │            │ --agent     SYSTEM, in the session the user sees         │
└──────────────▲───────────────┘            │  SendInput, smoothing, cursor                            │
               │                            │      │ starts                                            │
               │ SSH, only to install       │      ▼                                                   │
               │                            │ --user-task the user: their cursor and mouse settings    │
               │                            │                                                          │
               └────────────────────────────┼─ --settings administrator: window with the settings      │
                                            │  --tray     the user: icon next to the clock             │
                                            └──────────────────────────────────────────────────────────┘
```

## One program, several processes

The first argument decides what the executable is. Nothing that does not need a window loads one.

| Command | Runs as | Purpose |
|---|---|---|
| (none) | user | Not installed, or another version is: setup window. Otherwise the tray icon and the settings |
| `--tray` | user | Tray icon. Starts at logon |
| `--settings` | administrator | Settings window |
| `--install`, `--uninstall`, optional `--quiet` | administrator | Install, update, remove |
| `--service` | SYSTEM, by the service manager | Talks to the TVs |
| `--agent <pipe>` | SYSTEM in the user's session, by the service | Injects input |
| `--user-task <task>` | logged-on user, by the agent | What needs the user's own profile |

A process that starts itself again with administrator rights adds `--elevated`. If it still has none, for example for a
standard user with UAC turned off, it says so instead of asking again.

Why so many:

- A service can listen before anybody is logged on, but it has no desktop to send input to. The agent has one. Because it
  is SYSTEM, it also reaches the logon screen, permission prompts and the windows of administrators.
- The service keeps the connection to the TV. When another user logs on, it starts a new agent, and the TV notices nothing.
- The cursor and the mouse speed belong to the profile of the user, so Windows loads them back from there.
- The settings contain the keys that control PC and TV. Only administrators can read and change them, so that window asks
  for permission. The tray does not need to.

## Source

| Folder | Contents |
|---|---|
| `crates/link` | The encrypted connection and its messages. Runs on any system |
| `crates/tv` | Builds the TV package and installs it over SSH. Contains the built `tv-app` |
| `crates/host` | Everything about Windows: settings file, service, agent, cursor, network adapters, installation |
| `app` | The executable: command line, tray, windows. Little more than glue |
| `app/ui` | The user interface, a web page in WebView2 |
| `app/icons` | Icons and the cursor: SVG sources and the files made from them with `npm run icons` in `app/ui` |
| `tv-app` | The TV app and its background service |
| `tools` | Collects the licences of the libraries |

`app` knows the other crates, `crates/host` and `crates/tv` know `crates/link`, and that is all.

The connection between TV and PC is described in [protocol.md](protocol.md).

## User interface

Settings and setup are the same web page, drawn by WebView2 through [Tauri](https://tauri.app). The page can do only what
`app/src/commands.rs` offers; it has no access to files, the network or other pages. Keys and passphrases never reach it,
except for the passphrase that the user types into it.

- `app/ui/src/backend.ts` is the whole interface between the page and the program. `tauri.ts` implements it with the commands,
  `fake.ts` with made-up states for the browser (`npm run dev`). The Rust side of the types is `app/src/view.rs`.
- All texts are in `texts.ts`, English and Polish with the same type: a missing translation does not compile. The few that
  appear without the page, in the tray and in message boxes, are in `app/src/texts.rs`.
- Changes are saved at once. `saving.ts` sends them one after another and leaves out what is already outdated.
- WebView2 keeps its files in `%LOCALAPPDATA%\MagicRemoteBridge\WebView2`, in `elevated` for windows with administrator
  rights and in `user` for the others, as Microsoft recommends. Uninstalling removes the folder of the account it runs as.
- If the setup window cannot be shown after the user has agreed to install, the installation runs anyway, with a progress
  window of Windows.

- While the user chooses keys for a remote button, a low-level keyboard hook (`app/src/keyboard.rs`) passes every key to
  the page instead of Windows, so that the Windows key and Print Screen can be chosen too. It lets go when the page says so,
  when the window is not in front any more, and after 30 seconds at the latest.
- An open settings window waits for a named event, so that the tray can bring it to the front without asking for
  administrator rights again.

Uninstalling uses the message boxes of Windows instead of the page, so that it works even if WebView2 does not.

## What the TV app is installed with

Port, PC addresses, pairing key, HDMI input and a few options are written into the TV package when it is built. So a change
of these needs the app to be installed again. The settings remember what was installed last, compare it and say so.

## Files on the PC

| Place | Contents | Who can read it |
|---|---|---|
| `C:\Program Files\MagicRemoteBridge` | The program | everybody |
| `C:\ProgramData\MagicRemoteBridge\config.json` | Settings and keys | administrators |
| `C:\ProgramData\MagicRemoteBridge\status.json` | What the service is doing, for the tray | everybody |
| `C:\ProgramData\MagicRemoteBridge\logs` | Logs without keys, commands or typed text | administrators |

## Version

The repository always says 0.0.0: in Cargo.toml, Cargo.lock and the package.json files. `build.ps1 -Version 1.2.3` passes
the version to the build through two environment variables, so no tracked file changes and nothing has to be put back:

- `MRB_VERSION` is read at compile time by `mrb_host::VERSION` (`option_env!`, falling back to the 0.0.0 of Cargo.toml).
  Everything takes the version from there: the setup and its entry in *Apps & features*, the about text, the comparison
  with the app on the TV, and the TV package (appinfo, packageinfo and control), which is built from it when it is
  installed.
- `TAURI_CONFIG` (`{"version": "1.2.3"}`) is merged into `app/tauri.conf.json` by tauri-build and becomes the version
  resource of the exe.

Cargo rebuilds what depends on either when it changes. `build.ps1` accepts only three numbers from 0 to 65535 without
leading zeros, which suits both the version resource of Windows and webOS, and checks the result's version resource.
0.0.0 marks a development build: the setup installs it over any version and any version over it, and says so. Numbered
versions are compared; installing an older one over a newer one asks first.

GitHub Actions: `.github/workflows/ci.yml` checks and builds every change; `.github/workflows/release.yml` runs when a
release is published, takes the version from its tag (`1.2.3`, without a `v`), builds it from scratch without caches and
attaches the setup and its checksum to the release. Only that last step may write to the repository.

## Build

`build.ps1` builds the TV app, the user interface and then the executable, which contains both. The C runtime is linked
statically, so the result is one file that needs nothing but Windows and WebView2.
