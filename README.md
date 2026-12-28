# key-b0x

`key-b0x` is a desktop app for playing Slippi on keyboard on Windows and Linux.
It writes directly to Slippi's pipe controller backend, so you do not have to
set up a virtual gamepad, old drivers, or AutoHotkey just to get started.
It builds on earlier work from
[agirardeau/b0xx-ahk](https://github.com/agirardeau/b0xx-ahk) and
[JonnyHaystack/HayBox](https://github.com/JonnyHaystack/HayBox).

Right now `key-b0x` is focused on Slippi / Ishiiruka, with an optional vJoy
virtual-gamepad output for other games such as Melee Unlocked.

![key-b0x desktop app dashboard](docs/assets/key-b0x-dashboard.png)

## Download

1. Open the [latest release](https://github.com/lillbaskern/key-b0x-nerfs/releases/latest).
2. Click `Assets` if the files are collapsed.
3. Download the file for your platform:

- Windows: `key-b0x_*_windows_x64-setup.exe`
- Linux: `key-b0x_*_linux_x86_64.AppImage`

If you just want to use the app, you do not need to build anything in this
repository.

## Quick Start

1. Download and open `key-b0x`.
2. Confirm your Slippi user folder in the app and continue. `key-b0x` installs
   its controller profile for you.
3. In Dolphin / Ishiiruka, open the controller settings, set Port 1 to
   `Standard Controller`, select the `key-b0x` profile, and press `Load`.
4. Run the keyboard test and make sure your intended key combinations all show
   up at the same time.
5. Start Slippi and play.

## Melee Unlocked and Other Games (vJoy)

Slippi's pipe backend only exists inside Slippi Dolphin, so games like
**Melee Unlocked** (a native port, not Dolphin) never see the pipe. To play
them with your key-b0x layout, route output through a vJoy virtual gamepad:

1. In `key-b0x`, open **Settings → Output** and turn on **Detectable by other
   programs**. A warning explains that the vJoy driver is required; only after
   you confirm does key-b0x download and install it (Windows asks for
   permission once).
2. If the virtual pad isn't set up yet, key-b0x offers to open **Configure
   vJoy** for you. Enable **Device 1** if it's off, set the number of
   **buttons to 12**, click **Apply**, and close the window — the B0XX layout
   uses all 12 (the D-pad lives on buttons 9–12). key-b0x checks the count and
   finishes enabling the toggle.
3. Start the game. Melee Unlocked recognizes the b0xx-ahk vJoy layout and
   applies the B0XX mapping automatically. Other games can bind the pad
   normally: main stick `X`/`Y`, C-stick `Rx`/`Ry`, L trigger `Slider0`,
   R trigger `Z`, buttons in B0XX order.

Turn the toggle off to go back to the Slippi pipe (the driver stays installed
but idle). Everything also works with a manual [vJoy](https://vjoystick.net/)
install if you prefer.

## Why Use It?

- One desktop app instead of a multi-step driver and script setup
- Guided onboarding for Slippi path detection, profile install, and keyboard
  testing
- In-app rebinding for controls and runtime settings
- Optional vJoy output for Melee Unlocked and other non-Slippi games
- Built-in update checks and in-app updates
- Native support for Windows and Linux

## Need Help?

- [Getting started and troubleshooting](docs/getting-started.md)
- [Architecture notes](docs/architecture.md)
- [Maintainer release runbook](docs/releasing.md)

## Development

```bash
cd apps/desktop
npm install
npm run dev
```

Useful commands:

- `npm run typecheck`
- `npm run test`
- `npm run build`

Release builds use `npm run build`, which delegates to `tauri build`.

For the Rust/Tauri layout, see [docs/architecture.md](docs/architecture.md).

## Notes

- The app captures from all active keyboards in the current session.
- Linux in-app updates work best when the AppImage stays in a stable writable
  location such as `~/Applications/key-b0x.AppImage`.
