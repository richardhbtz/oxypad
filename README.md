<div align="center">

<picture>
      <img src="assets/icon.png" width="200" />
</picture>

# oxypad

An **Open Source** alternative to **Soundpad**, made with **Rust**

Works on **Windows**, no virtual cable needed

</div>

## ⚡️ Quick start

1. Download the installer or the portable version from [Releases](https://github.com/richardhbtz/oxypad/releases), or
   [build](#️-building) it, then open oxypad
2. Go to **Settings** and click **Install** next to your microphone
3. Drop some sounds in and talk to your friends

## 🖼️ Preview

<div align="center">
<picture>
      <img src="assets/preview/oxypad-preview.png" width="800" />
</picture>
</div>

## ⚙️ Building

Before building this app, you must have the latest stable [Rust](https://www.rust-lang.org/tools/install) and the
Visual Studio C++ build tools installed on your machine.

1. Clone this repository to your local machine
2. Run `cargo build --release` to build the application. You will find it in `target\release`.

## 📖 Usage

Drop audio files on the window or click **Add sounds**. Each one opens in the clip editor, where you can trim it, add
fades, change its volume and set a hotkey. The original file is never changed.

Closing the window keeps oxypad in the tray, so your hotkeys still work. To exit, right-click the tray icon and click
**Quit**.

Supports `mp3`, `m4a`, `aac`, `mp4`, `wav`, `flac` and `ogg`.

## 📌 Good to know

To remove it from your microphone, go to **Settings** and click **Uninstall**.

> [!NOTE]
>
> ### Unsigned audio effect
>
> Windows only loads signed audio effects by default, and oxypad's is not signed. Installing it lets any unsigned audio
> effect load and turns off Windows' protected audio, so some DRM-protected playback may stop working. Uninstalling
> puts the setting back.

> [!WARNING]
>
> ### Anti-cheats
>
> Because the audio effect is unsigned, it may trigger anti-cheats. It loads into Windows' audio process and never into
> a game.

## 🤝 Contributing

Contributions to this project are welcome. If you find a bug or would like to suggest a new feature, please open an
issue on this repository.

## 📜 License

This project is licensed under the MIT License. See the [LICENSE](./LICENSE) file for details.
