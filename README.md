<p align="center">
  <img src="app/icons/icon.svg" width="128" height="128" alt="MagicRemoteBridge icon">
</p>

<h1 align="center">MagicRemoteBridge</h1>

<p align="center">
  <b>Your LG TV remote, now a mouse and keyboard for your Windows PC.</b>
</p>

<p align="center">
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
  <img alt="LG webOS TV 4 and later" src="https://img.shields.io/badge/LG%20webOS%20TV-4%2B-A50034">
  <img alt="Licence: Apache-2.0" src="https://img.shields.io/badge/licence-Apache--2.0-4c6ef5">
</p>

<p align="center">
  Made with 🤖 Claude and ☕ coffee
</p>

---

Control a Windows PC with the remote of your LG TV. The PC is connected to the TV with HDMI; you point the remote at the
screen and the Windows cursor follows. Click, scroll, type with the TV keyboard, pause a film, all from the sofa.

- Pointer, click, right click (hold OK), dragging, wheel, TV keyboard, and the buttons that webOS passes on to apps: arrows,
  OK, Back, digits, colour buttons, channel and playback buttons (not volume, Home, settings or the microphone)
- Smooth pointer movement and a large cursor that you can see from the sofa; your own cursor comes back when you use a mouse
- Works in administrator windows, in permission prompts and on the Windows logon screen
- Every button can press keys, a mouse button, or run a command
- Wakes the PC up, and can shut it down after asking (see [Waking the PC](#waking-the-pc))
- One setup file. Nothing else to install, no command line

## Requirements

- Windows 10 or 11, 64-bit
- LG TV with webOS TV 4 or newer (models from 2018 on) and a remote with a pointer
- TV and PC in the same network, and the PC connected to the TV with HDMI
- A free [LG developer account](https://webostv.developer.lge.com), because the TV only accepts apps from outside the LG
  store in Developer Mode. Developer Mode ends after some time unless it is extended. MagicRemoteBridge extends it
  automatically (an option in *Advanced*); while it does, LG's Developer Mode app may flash up on the TV for a moment.

## Install

1. Download
   [MagicRemoteBridge-Setup.exe](https://github.com/kmaciej98/MagicRemoteBridge/releases/latest/download/MagicRemoteBridge-Setup.exe)
   (all versions are on the [releases](https://github.com/kmaciej98/MagicRemoteBridge/releases) page), open it and
   choose **Install**. The program is not signed, so Windows SmartScreen may warn you: choose **More info**,
   then **Run anyway**.
2. The settings open and ask for your TV.

To update, open the newer setup file. Your settings stay.

## Add a TV

On the TV:

1. Install the app **Developer Mode** from LG Content Store, open it and sign in with your LG developer account.
2. Turn on **Dev Mode Status**. The TV restarts.
3. Open the app again and turn on **Key Server**.

On the PC:

4. Enter the address of the TV and the passphrase that the Developer Mode app shows, then choose **Connect**. You find
   the address on the TV in the network settings.
5. Choose the HDMI input that the PC is connected to, and **Install on TV**.

From now on, open **MagicRemoteBridge** on the TV. It shows the picture of the PC, and the remote controls it.

If the address of the PC changes later, the settings tell you to install the app on the TV again. A fixed address for the
PC in your router avoids that.

### If something does not work

| What you see | What helps |
|---|---|
| The TV does not answer | The TV must be on and in the same network as the PC. Check the address |
| Key Server is off | Open the Developer Mode app on the TV and turn on Key Server |
| The picture stays black | Check that the PC is on and connected to the HDMI input chosen in the settings, and that the TV app says the same input. If the input was wrong, choose the right one and install again |
| The app disappeared from the TV | Developer Mode expired. Turn it on again and install the app again |
| The TV app cannot find the PC | Look at the status at the top of the settings. Other security programs may block the port, 41230 by default |

### Waking the PC

When the PC is off, the app on the TV shows that it cannot reach it (or that there is no picture on the HDMI input) and
offers **Wake the PC**. This sends a Wake-on-LAN signal, which works only if Wake-on-LAN is turned on in the BIOS or UEFI
of the PC and in the properties of its network adapter (*Device Manager > Network adapters > Power Management* and
*Advanced*). A cable connection works much more reliably than Wi-Fi.

## Security

- TV and PC know each other by a secret key that is made on your PC and delivered with the TV app. Nobody without that key
  can send input, and everything between TV and PC is encrypted (ECDH P-256, AES-256-GCM). The details are in
  [docs/protocol.md](docs/protocol.md).
- The key reaches the TV over the SSH access of Developer Mode. Turn **Key Server** off in the Developer Mode app once
  the TV is added. Anybody who can log in to the Developer Mode of your TV can read the key.
- The firewall rule lets in connections from your local network only.
- The program runs as a Windows service, because only a service can reach the logon screen and permission prompts. Commands
  that you bind to buttons run as the user who is logged on, not as the system.
- Keys and settings are in `%ProgramData%\MagicRemoteBridge`, readable for administrators only.
- The program collects nothing and talks to nobody but your TV.

Anybody who holds the remote controls the PC while the app is open. Treat it like a wireless keyboard.

## Uninstall

In Windows: *Settings > Apps > Installed apps > MagicRemoteBridge*. The app on the TV can be removed before that in the
settings of the program, or later on the TV.

## Build

You need [Rust](https://rustup.rs) with the MSVC tools, and [Node.js](https://nodejs.org) 22.18 or newer.

```powershell
.\build.ps1
```

The result is `dist\MagicRemoteBridge-Setup.exe`, a development build with the version 0.0.0: it installs over any
version, and any version installs over it. `.\build.ps1 -Version 1.2.3` builds a numbered version. How it all works is
in [docs/architecture.md](docs/architecture.md).

To look at the user interface in a browser, without the program:

```powershell
cd app\ui
npm ci
npm run dev
```

Then open <http://localhost:5173/?scene=connected>. The other scenes are listed in `app/ui/src/fake.ts`.

### Releases and versions

The version is never written into the code: the files in the repository say 0.0.0, and the build sets the real one.

1. On GitHub, create a release with a new tag `X.Y.Z` (for example `1.0.0`, without a `v`) and publish it.
2. The *Release* workflow checks and builds that version and attaches `MagicRemoteBridge-Setup.exe` and its SHA-256
   checksum to the release. The download link above always points at the newest release.

Every push to `main` and every pull request runs the *CI* workflow, whose development build can be downloaded from the
run.

## Licence

Copyright 2026 kmaciej98

Licensed under the [Apache License 2.0](LICENSE). If you pass the program on, changed or not, keep the [NOTICE](NOTICE)
file with the name of the author. The licences of the libraries in it are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).

This is an unofficial project. It is not affiliated with, endorsed or supported by LG Electronics. LG and webOS are
trademarks of LG Electronics Inc. Windows is a trademark of Microsoft Corporation.
