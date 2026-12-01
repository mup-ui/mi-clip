# mi-clip

Lightweight replay clipping for Windows and macOS, like Medal but local: no account, no uploads, no connectors. miclip keeps a rolling buffer of your screen (or a single app window) and saves a clip of the last N seconds when you press the clip hotkey.

## How it works

- A tiny ffmpeg process records the screen in short segments while miclip runs, so clipping is instant and the buffer only costs a few percent of CPU at default settings.
- Audio (system sound and/or microphone) is captured in Rust into a bounded in-memory buffer and muxed into the clip when you press the hotkey.
- Clips are saved as MP4 (H.264 + AAC) to a folder you choose.

## Features

- **Hotkey** (default `F2`, combos like `Ctrl+Shift+X` work too)
- **Tap or hold trigger**: tap clips the last 30s; in hold mode, holding the key keeps recording and adds that time to the clip
- **Clip sound**: built-in chime, or your own sound file, with volume control
- **Capture modes**: whole monitor, the focused app window, or a specific window (window capture is Windows only; on macOS the focused app clips its monitor)
- **App detection**: miclip lists your open apps and you can tick the ones it should focus on; it follows you between watched apps
- **Audio**: system sound, microphone, both, or per-app audio focus (Windows 10 2004+); separate mic track option
- **Quality control**: fps, quality slider, resolution scale, hardware encoding (NVidia NVENC on Windows, VideoToolbox on macOS), audio bitrate
- **Everything local**: settings live in a JSON file in your config folder, no account

## Downloads

Prebuilt installers and portable builds are attached to [GitHub Releases](../../releases) for:

- Windows 10/11 x64 (NSIS installer + portable zip)
- macOS 11+ (dmg for Apple Silicon and Intel)

The releases bundle ffmpeg, so nothing else needs to be installed.

To build one yourself, push a tag like `v0.1.0` and the release workflow attaches the artifacts, or run:

```
npm install
npm run tauri build
```

## macOS notes

- Screen and audio capture need permissions: System Settings > Privacy & Security > Screen Recording, and Microphone if you use it.
- Capturing desktop audio on macOS needs a virtual loopback device such as [BlackHole](https://existential.audio/blackhole/). Install it, then pick it as the "System audio source" in miclip's Audio settings.

## Development

- Frontend: plain HTML/CSS/JS in `src/` (no framework, no build step)
- Backend: Rust + Tauri 2 in `src-tauri/`
- `tools/gen_assets.py` regenerates the icons and the default chime

## License

See [LICENSE](LICENSE).
