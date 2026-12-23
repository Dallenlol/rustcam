# Third-party work

## Samples behind the virtual camera

The media source in `crates/source` follows two MIT-licensed samples in its object model, its attributes and its event order:

- VCamSample, https://github.com/smourier/VCamSample, Copyright (c) 2024-2026 Simon Mourier
- The VirtualCamera sample in Windows-Camera, https://github.com/microsoft/Windows-Camera, Copyright (c) Microsoft Corporation. All rights reserved.

Both use this licence text:

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

## Direct dependencies

Licences as each crate states them in its `Cargo.toml`.

| Crate | Version | Licence | Used for |
| --- | --- | --- | --- |
| windows | 0.101.0 | MIT OR Apache-2.0 | Windows APIs |
| windows-core | 0.101.0 | MIT OR Apache-2.0 | COM classes |
| serde | 1.0.230 | MIT OR Apache-2.0 | settings and messages |
| serde_json | 1.0.157 | MIT OR Apache-2.0 | settings and messages |
| anyhow | 1.0.105 | MIT OR Apache-2.0 | errors |
| eframe | 0.38.1 | MIT OR Apache-2.0 | control window |
| winit | 0.30.13 | Apache-2.0 | control window |
| rfd | 0.16.1 | MIT | file dialog |
| embed-resource | 3.0.12 | MIT | build step only |

## Fonts inside rustcam.exe

They come with eframe through `epaint_default_fonts` 0.38.1. The control window uses them when a Windows font is missing or lacks a character.

| Font | Licence |
| --- | --- |
| Ubuntu Light | Ubuntu Font Licence 1.0 |
| Hack | MIT, with parts under the Bitstream Vera licence |
| egui-icons, a subset of emoji-icon-font | MIT |
