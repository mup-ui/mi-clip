# miclip

it records your screen in the background the whole time, so you always have the last 30 seconds saved. press F2 and those 30 seconds become a clip file. hold F2 and it records for as long as you hold. runs in the tray.

no account, no login, nothing. ffmpeg is included in the download so you dont install anything else.

## what it does

- always keeps a rolling buffer, tap to save it, hold to record longer
- capture your whole monitor, the app you have open, or one specific window
- system audio, mic, or both. per app audio on windows
- hardware encoding if your gpu can do it, plus fps/quality/resolution settings
- pick your own save folder and file name pattern ({date} {time} {app})
- watched apps, so it clips the right window when you're in a game
- recent clips list, click to open the folder
- sound plays when a clip saves (use your own sound file or the built in chime)
- can start with windows, and you can pause the buffer from the tray

## install

grab the installer from [releases](https://github.com/mup-ui/mi-clip/releases). windows has an installer or a portable zip, mac has a dmg that works on both intel and apple silicon.

default hotkey is F2. you can change it in the hotkey tab, just click the box and press whatever combo you want.

## if it breaks

log file is at %APPDATA%\miclip\miclip.log on windows, ~/.config/miclip/miclip.log on mac and linux. send me that if something goes wrong.

## build it yourself

you need rust. on windows put ffmpeg.exe in a ffmpeg/ folder next to the exe, on mac it comes from the bundle or your PATH.

```
cargo build --release
```
