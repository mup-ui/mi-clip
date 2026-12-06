# miclip

Clip the last 30 seconds of your screen with one key press.

miclip records your screen in the background the whole time. When something
happens, you hit your hotkey (F2 by default) and the last 30 seconds get saved
as a clip. That's it. It sits in your tray, out of the way.

No account. No ads. No bloat. It works on Windows and macOS.

## How it works

1. miclip starts with your PC (optional) and quietly keeps a rolling buffer of
   your screen.
2. Something happens in your game, on a call, wherever.
3. Press F2. The clip is saved to your videos folder and you hear a little
   sound so you know it worked.

Hold the hotkey instead of tapping it and the clip keeps going as long as you
hold, up to a max length you set.

## Features

- Replay buffer: always recording, clip the past
- Tap to clip, or hold to extend
- Capture a whole monitor, the focused app, or a specific window
- System sound, microphone, or both, with per-app audio on Windows
- Hardware encoding when your GPU supports it
- Frame rate, quality, and resolution controls
- Custom clip sound and volume, or the built-in chime
- Custom save folder and file name patterns ({date} {time} {app})
- Watched apps: focus the clip on an app's window automatically
- Recent clips list with one-click open
- Start with Windows
- Dark and light theme
- Pause the buffer from the tray when you don't want it running

## Install

Grab the latest installer from
[Releases](https://github.com/mup-ui/mi-clip/releases):

- Windows: `miclip_x.y.z_x64-setup.exe` (or the portable zip if you don't want
  an installer)
- macOS: `miclip_x.y.z_universal.dmg` (works on Intel and Apple Silicon)

ffmpeg is bundled, you don't need to install anything else.

## Hotkey

Default is F2. Click the hotkey box in the Hotkey tab and press whatever combo
you want. Tap or hold behavior is a setting.

## Why native?

There is no web browser inside this app. The window is plain native Rust, so
there is no WebView2, no GPU compositing weirdness on dual-GPU laptops, and no
"gray screen that doesn't respond". If something ever does go wrong, check the
log at `%APPDATA%\miclip\miclip.log` (Windows) or `~/.config/miclip/miclip.log`
(macOS and Linux).

## Building from source

You need Rust. On Windows, put `ffmpeg.exe` next to the built exe in a
`ffmpeg/` folder (or have ffmpeg on your PATH). On macOS, ffmpeg is picked up
from the app bundle or PATH.

```
cargo build --release
```
