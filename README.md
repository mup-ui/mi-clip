# miclip

miclip records your screen in the background the whole time, so the last 30 seconds are always saved and ready. Press your hotkey and those 30 seconds become a clip file. Hold the hotkey and it records for as long as you hold it. It lives in your tray and stays out of the way.

No account, no login, none of that. ffmpeg comes with the download on Windows and Mac, so you don't have to install anything.

## What it does

1. Keeps a rolling buffer of your screen. Tap the hotkey to save the last 30 seconds, hold it to record longer.
2. Capture your whole monitor, the app you have open, or one specific window.
3. System audio, mic, or both at the same time. Per app audio on Windows.
4. Hardware encoding if your GPU supports it, plus fps, quality and resolution settings.
5. Pick your own save folder and file name pattern ({date} {time} {app}).
6. Watched apps, so the clip focuses the right window when you're in a game.
7. Recent clips list, one click to open a clip or its folder.
8. A sound plays the moment you press the hotkey. Use the built in chime or your own file.
9. Optional start with Windows, and you can pause the buffer from the tray.
10. Checks GitHub for a new version and can download and run the update for you. You can also check yourself in the Advanced tab.

## Install

Grab the installer from [releases](https://github.com/mup-ui/mi-clip/releases).

1. Windows: installer exe or a portable zip.
2. Mac: a dmg that works on both Intel and Apple Silicon.
3. Linux: a tar.gz with the binary. It needs ffmpeg installed (`sudo apt install ffmpeg`), X11 (Wayland is not supported yet), and PulseAudio or PipeWire with `pactl` for system sound. The tray icon needs a status notifier running, which every mainstream desktop has.

The default hotkey is F2. Want a different one? Open the Hotkey tab, click the box and press the combo you want.

## Updating

The app checks GitHub for a new version every launch. On Windows one click downloads the installer and runs it. On Mac it downloads the dmg and opens it. On Linux it opens the releases page.

For this to work it needs a direct connection to api.github.com and github.com (objects.githubusercontent.com for the download). If your network blocks GitHub, runs through a proxy miclip cannot see, or a firewall eats TLS to api.github.com, the check fails and it tells you so. Nothing else is required, no account, no token.

## If something breaks

The log file is at %APPDATA%\miclip\miclip.log on Windows and ~/.config/miclip/miclip.log on Mac and Linux. Send me that if you report a problem and I can actually fix it.

## If Windows blocks saving a clip

If a clip fails to save and Windows pops up something about controlled folder access, that is Windows Security blocking miclip from writing to protected folders like Videos. It treats unknown apps like ransomware. Fix it in Windows Security > Virus & threat protection > Ransomware protection > Controlled folder access and allow miclip (or ffmpeg), or just pick a save folder that is not protected.

## Build it yourself

You need Rust. On Windows put ffmpeg.exe in a ffmpeg/ folder next to the built exe, on Mac it comes from the app bundle or your PATH, on Linux it comes from your PATH.

```
cargo build --release
```

Linux build deps: pkg-config, libgtk-3-dev, libasound2-dev, libxkbcommon-dev, libxkbcommon-x11-dev, libssl-dev.
