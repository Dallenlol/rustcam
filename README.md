# RustCam: a lightweight virtual camera for Windows 11 with LUTs, colour and gimbal control

RustCam is free, open source webcam software for Windows 11. It puts LUTs, colour, zoom and gimbal control on your webcam and sends the result to Zoom, Microsoft Teams, Google Meet, Discord and OBS as a virtual camera. It sits in the tray and uses about 7 MB while nothing films.

It works with any webcam that Windows lists. With a **DJI Osmo Pocket 3** as the webcam you can also pan, tilt, roll and zoom it from your PC. RustCam records 16:9 and 9:16 video with your microphone too.

<p align="center">
  <a href="https://github.com/Dallenlol/rustcam/releases/latest/download/rustcam.exe"><img src="https://img.shields.io/badge/Download_for_Windows_11-rustcam.exe-2563eb?style=for-the-badge" alt="Download RustCam for Windows 11 (rustcam.exe)" height="40"></a>
</p>

<p align="center">
  <img src="docs/osmo-pocket-3-webcam-gimbal-lut-windows.png" alt="Two pages of the RustCam window on Windows 11: gimbal joystick and zoom for a DJI Osmo Pocket 3, and LUT and colour sliders">
</p>

## Start in 3 steps

1. **[Download rustcam.exe](https://github.com/Dallenlol/rustcam/releases/latest/download/rustcam.exe)** and run it. RustCam is not signed, so Windows will probably warn you. Click **More info**, then **Run anyway**. Choose **Yes** to install and allow the one administrator prompt.
2. **Plug in your camera.** On an Osmo Pocket 3, choose **Webcam** on its screen.
3. **Choose RustCam as the camera** in Zoom, Teams, Meet, Discord or OBS. Click the lens icon near the clock to change the picture.

[Features](#features) · [FAQ](#faq) · [Numbers](#numbers) · [Limits](#limits) · [Privacy](#privacy) · [Build from source](#build-from-source)

## Features

You keep your own webcam. RustCam takes its picture, changes it on the graphics card, and offers the result to other apps as a second camera called "RustCam".

- **LUTs:** add a `.cube` file or drop one on the window, then set its strength.
- **Colour:** exposure, contrast, saturation, warmth and tint.
- **Gimbal and zoom:** a joystick, **Face me**, **Face away**, **Level and centre**, and a slider for each movement your camera has. You can also drag the picture to aim and scroll on it to zoom.
- **Recording:** click **Record** on the picture. Choose 16:9 or 9:16 and a microphone. You get a 1080p MP4 in `Videos\RustCam`.
- **Camera choice:** pick the webcam, 1080p or 4K from the camera, and mirror.
- **Tray app:** the webcam is open only while an app or the RustCam window uses the picture. RustCam lets go of it about three seconds later.
- **Light and dark mode**, or the same as Windows.
- **Updates from GitHub:** one button on the **Settings** page.

<p align="center">
  <img src="docs/webcam-recorder-16-9-and-9-16.png" alt="Recording webcam video in RustCam, with the choice between 16:9 and 9:16 and the microphone level">
</p>

### Supported cameras

| Camera | LUTs, colour, recording | Pan, tilt, roll | Zoom |
| --- | --- | --- | --- |
| DJI Osmo Pocket 3 over USB | Yes | Yes | Yes, 1x to 4x |
| Any other webcam that sends H.264, MJPEG, NV12 or YUY2 | Yes | Only if the camera offers it to Windows | Only if the camera offers it to Windows |

The gimbal buttons and scales are made for the Pocket 3. On another camera with motors the numbers can be off, and **Face me** can point the wrong way.

## FAQ

### How do I use the DJI Osmo Pocket 3 as a webcam with LUTs?

1. Connect the Pocket 3 to your PC with a USB-C data cable and choose **Webcam** on its screen.
2. Open RustCam and go to the **Look** page.
3. Click **Add LUT** and choose a `.cube` file. Set the strength.
4. Choose **RustCam** as the camera in your call.

DJI has LUTs on its [Osmo Pocket 3 download page](https://www.dji.com/osmo-pocket-3/downloads). Use a "D-Log M to Rec.709" LUT only when the picture looks flat and grey. If the colours already look normal, use a creative LUT made for Rec.709.

### Can I control the Osmo Pocket 3 gimbal from my PC?

Yes, while it is connected as a USB webcam. RustCam can pan, tilt, roll and zoom it. You do not need a phone for that.

### Is there a DJI Mimo app for PC?

RustCam is not DJI Mimo and does not replace it. It covers the webcam part on Windows 11: aiming, zoom, LUTs, colour and recording to your PC. Use Mimo on your phone for firmware updates and to get footage off the camera.

### Osmo Pocket 3 webcam mode is not working. What can I check?

- Choose **Webcam** on the camera's screen after you plug it in.
- Use a USB cable that carries data. Some cables only charge.
- Close other programs that use the Pocket 3. Only one program at a time can hold the camera.
- In RustCam, open the **Camera** page and check which camera is chosen.

### Is there a lightweight OBS virtual camera alternative for Windows 11?

If you run OBS only to put a LUT, colour or zoom on your webcam, RustCam can do that part without OBS. If you need scenes, overlays, screen capture or streaming, keep OBS. RustCam also shows up in OBS as a camera.

### How do I use a LUT on my webcam in Zoom, Teams, Google Meet or Discord?

Add the LUT in RustCam, then choose **RustCam** as the camera in the app's video settings. The app gets a picture that already has the LUT on it.

### Is RustCam an alternative to Logitech Capture or Logi Tune?

For LUTs, colour and recording, yes, and with webcams of any brand. Zoom, pan and tilt work if your Logitech camera offers them through the standard Windows camera controls. RustCam does not update firmware, blur your background or set up mice and keyboards. It also does not change the camera's own focus and exposure.

### Can RustCam zoom any webcam?

No. It uses the zoom of the camera itself. If your webcam has no zoom that Windows can control, the zoom slider does not appear.

### Can I record vertical 9:16 video with a webcam?

Yes. Click **Record** on the picture and choose **9:16**. The file is 1080x1920. It is cut from the middle of the 1080p picture and enlarged, so it has less detail than a 16:9 recording.

### Why is RustCam missing from the camera list in Zoom or Discord?

- RustCam must be installed. If you chose **No** at the install question, other apps do not see the camera.
- RustCam must be running. Look for the lens icon near the clock.
- Restart the other app, because some apps read the camera list only at the start.
- Windows can add "Windows Virtual Camera" to the name.

### Why does Windows warn about rustcam.exe?

The file has no paid code-signing certificate, so Windows SmartScreen does not know who made it. Download it only from [this repository](https://github.com/Dallenlol/rustcam/releases). The code is here to read, and you can [build it yourself](#build-from-source).

Smart App Control, a separate Windows 11 setting, can block unsigned programs without a **Run anyway** button. A work PC can do the same.

### Why does it need administrator rights once?

Windows' own camera service loads the virtual camera. That service needs the files in a folder it can read, `C:\Program Files\RustCam`, and one entry in the machine-wide part of the registry. The app itself runs with your normal rights. Updating and uninstalling ask again.

## Numbers

| State | Private memory | Processor |
| --- | --- | --- |
| RustCam, idle in the tray | 7 MB | 0% |
| RustCam, live 1080p | 81 MB | 10% of one core |
| RustCam, live 4K from a Pocket 3 | about 300 MB | 3% of one core |
| RustCam window, while it is open | 79 MB more | 5% of one core more |
| RustCam window, while it records | 225 MB more | 13% of one core more |
| OBS, camera live | 361 MB | 19% of one core |

This is one PC with an Osmo Pocket 3. OBS ran with the scene that RustCam's author uses, on another evening. Your numbers will differ. Work done by the graphics card and by Windows' camera service is not counted for either program.

4K uses less processor time than 1080p because the Pocket 3 then sends H.264, which the graphics chip unpacks. In exchange it takes more memory and adds about 40 ms of delay. 1080p is the default.

You can measure on your own PC with [`tools/meter.py`](tools/meter.py):

```
python tools/meter.py --seconds 10 rustcam.exe
```

## Limits

- **Windows 11 only**, build 22000 or later. The Windows part that RustCam uses for its virtual camera does not exist in Windows 10.
- **Not signed.** SmartScreen warns when you run the download.
- **One program at a time can hold the camera.** While RustCam uses your webcam, choose **RustCam** in the other app, not the webcam.
- **RustCam must be running.** When you quit it, its camera disappears from other apps. Keep it in the tray, or turn on **Start with Windows** in the tray menu.
- **The virtual camera is always 1920x1080 at 30 fps.** In 4K mode RustCam films in 4K and sends 1080p.
- **Microsoft Teams is not tested yet.** It uses the same Windows camera list as the other apps. [Tell us how it goes](https://github.com/Dallenlol/rustcam/issues/new?template=bug.yml).
- **No sound in the virtual camera.** Choose your microphone in each app as before. RustCam uses a microphone only in the recording window.
- **LUTs must be `.cube` files**, 1D or 3D. A 3D LUT can have at most 65 points per side.
- **No background blur, face tracking or saved camera positions.**

## Privacy

- The picture is processed on your PC. RustCam uploads no video, sound or usage data, and there is no account.
- RustCam goes online only when you click **Check for updates** or **Update**. It then contacts GitHub.
- Recordings go to `Videos\RustCam`.
- Settings, LUTs and a small log of errors and camera state stay in `%USERPROFILE%\.rustcam`.

## Uninstall

Open **Settings > Apps > Installed apps**, find RustCam and choose **Uninstall**. The last program files go at the next restart. Your LUTs, settings and recordings stay until you delete them.

## Build from source

You need Windows 11, Rust 1.95 or later with the MSVC toolchain, and the Windows SDK.

```
git clone https://github.com/Dallenlol/rustcam.git
cd rustcam
cargo build --release
```

Run `target\release\rustcam.exe` to install your own build.

### How it works

- Media Foundation opens the webcam, and the graphics card decodes the video when it can.
- A Direct3D 11 shader applies the LUT and the colour.
- A small DLL inside the Windows camera service hands the finished picture to your apps, through the Windows 11 virtual camera interface (`MFCreateVirtualCamera`).
- The window is a separate process. Closing it frees its memory.

[`AGENTS.md`](AGENTS.md) has the map of the code.

## Contributing

Bug reports and pull requests are welcome. [Report a problem](https://github.com/Dallenlol/rustcam/issues/new?template=bug.yml), or [tell us how your camera works](https://github.com/Dallenlol/rustcam/issues/new?template=camera.yml). Reports about cameras other than the Pocket 3 help most.

[CONTRIBUTING.md](CONTRIBUTING.md) says how to build, test and measure. For a security problem, see [SECURITY.md](SECURITY.md).

## Licence

[MIT](LICENSE). Credits for the work RustCam builds on are in [THIRD-PARTY.md](THIRD-PARTY.md).

RustCam is an independent project. It is not affiliated with or endorsed by DJI, Logitech, OBS, Zoom, Microsoft, Google, Discord or the Rust Foundation. Those names belong to their owners. Other GitHub projects are also called RustCam. This one is `Dallenlol/rustcam`.
