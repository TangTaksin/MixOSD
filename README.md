# MixOSD

A tiny, native Rust **Windows 11 Volume + Per-App Mixer OSD**.

Press your keyboard **Volume Up / Down / Mute** keys to show a sleek dark rounded pill matching Windows 11's accent color — with **Master volume + active per-app Volume Mixer sliders** right underneath (suppressing the default single-bar Windows OSD).

![MixOSD Screenshot](assets/screenshot.png)

## Features
- Intercepts `VK_VOLUME_UP`, `VK_VOLUME_DOWN`, `VK_VOLUME_MUTE` via `WH_KEYBOARD_LL` (no system injection!)
- Reads active audio sessions via Windows Core Audio (`IAudioSessionManager2`)
- Shows the active **Output Device** at the bottom of the OSD — click it to expand an inline device picker and switch the default audio output device instantly (also available in the tray / right-click **Output Device** submenu)
- Auto-matches your Windows 11 Accent Color (`AccentPalette`) and Dark/Light mode
- Drag sliders, scroll mouse wheel on any row, or click any icon to mute
- Hovering pauses auto-hide; moving away fades out smoothly
- System tray icon: left-click to toggle mixer, right-click for **Hide Tray Icon**, **Pause Hook**, **Start with Windows**, and **Exit**
- When the tray icon is hidden, right-click anywhere on the Mixer OSD popup to access the menu, or re-run `MixOSD.exe` to restore the tray icon (CLI flags: `--hide-tray`, `--show-tray`)
- Zero runtime dependencies, ~500 KB–1.5 MB release binary

## Build
```powershell
cargo build --release
```
Binary output: `target\release\MixOSD.exe`
