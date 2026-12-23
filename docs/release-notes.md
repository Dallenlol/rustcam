# RustCam v0.1.0

First public release. RustCam is a light virtual camera for Windows 11. It puts LUTs, colour, zoom and gimbal control on your webcam and sends the result to Zoom, Google Meet, Discord and OBS.

**[Download rustcam.exe](https://github.com/Dallenlol/rustcam/releases/download/v0.1.0/rustcam.exe)** (Windows 11, one file)

## What it does

- Adds `.cube` LUTs and colour controls to any webcam that Windows lists.
- Pans, tilts, rolls and zooms a DJI Osmo Pocket 3 over USB. Other cameras get these controls only if they offer them to Windows.
- Records 1080p MP4 in 16:9 or 9:16 with your microphone.
- Sits in the tray and lets go of the webcam when nothing uses it.
- Has light and dark mode, and an update button on the **Settings** page.

## Install

1. Download `rustcam.exe` and run it.
2. Windows will probably show "Windows protected your PC", because the file is not signed. Click **More info**, then **Run anyway**. Do this only for a file you downloaded from this page.
3. Choose **Yes** to install and allow the one administrator prompt.
4. Plug in your camera. On an Osmo Pocket 3, choose **Webcam** on its screen.
5. Choose **RustCam** as the camera in your call app. Restart that app if RustCam is not in the list.

GitHub shows a SHA-256 checksum beside the file in **Assets**. To compare it, run this in PowerShell in your download folder:

```
Get-FileHash .\rustcam.exe
```

## Known limits

- Windows 11 only, build 22000 or later.
- The file is not signed. Smart App Control or a work PC can block it without a **Run anyway** button.
- One program at a time can hold the webcam. Choose RustCam in the other app, not the webcam.
- RustCam must be running, or its camera disappears from other apps.
- The virtual camera is always 1920x1080 at 30 fps and carries no sound.
- 9:16 recordings are cut from the middle of the 1080p picture and enlarged, so they have less detail than 16:9.
- The gimbal buttons are made for the Pocket 3. On other cameras with motors, directions and numbers can be off.

Found a problem? [Open an issue](https://github.com/Dallenlol/rustcam/issues) with your camera model, your Windows version and the app that shows it.

RustCam is not affiliated with DJI, Logitech or OBS.
