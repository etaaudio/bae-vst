<p align="center"><img src="https://raw.githubusercontent.com/etaaudio/bae/main/icons/icon-256.png" alt="BAE VST3 logo" width="128"></p>
<h1 align="center">BAE VST3</h1>
<p align="center">BAE's sound as a plugin for your music software.</p>

<p align="center"><b><a href="https://github.com/etaaudio/bae-vst/releases">Download for Mac and Windows</a></b> (early version)</p>

More bass, the warmth of a tube amp or tape, and a more natural sound on headphones, in any program that takes VST3 plugins.

## Set it up

1. [Download](https://github.com/etaaudio/bae-vst/releases) the zip for your computer:
   - Mac with an Apple chip (M1 or newer): `macOS-apple-silicon`
   - Mac with an Intel chip: `macOS-intel`
   - Windows: `windows-x64`

   Versions up to 0.1.1 have one zip for any Mac: `macOS-universal`.
2. Unpack it and put `BAE.vst3` in your plugin folder:
   - Mac: `~/Library/Audio/Plug-Ins/VST3`. macOS blocks it at first, as Apple hasn't checked it. To allow it, paste this in Terminal: `xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/VST3/BAE.vst3`
   - Windows: `C:\Program Files\Common Files\VST3`
3. Scan for new plugins in your music software and add **BAE** to a track.

It has no window of its own yet: your software shows its controls as a list.

Only want it for YouTube or Spotify? Get [BAE for your browser](https://github.com/etaaudio/bae).

[Licence](LICENSE). The finished plugin is under the GPLv3.

---

**[Advanced](docs/ADVANCED.md)**: speed, what differs from the browser version, and building it yourself.
