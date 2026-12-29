# BAE VST3: advanced

[Back to the simple page](../README.md)

BAE's Tone chain as a VST3 plugin: B-Mode, Harmonics (300B, 845, 6SN7, 12AU7, tape, vinyl,
Custom 2nd to 6th, four saturators), crossfeed (presets, Custom, Mono, Resistor), gain and the
clip guard. Oversampling for Harmonics and the clip guard: off, 2x, 4x (default), 8x or 16x.
Not included yet: convolution, speed, stage reordering, a custom editor.

## Performance

One core at 48 kHz (Apple Silicon), B-Mode, 300B, crossfeed, gain and clip guard all on:

| Oversampling | CPU |
| --- | --- |
| Off (1x) | 0.22% |
| 2x | 0.93% |
| 4x (default) | 1.6% |
| 8x | 2.1% |
| 16x | 4.0% |

Stages that are off cost nothing; everything off is 0.06%. Oversampling uses cascaded polyphase
IIR half-band filters (near-zero latency) and runs left and right side by side.

## Differences from the extension

- Stage order is fixed: B-Mode, Harmonics, Crossfeed, Gain, Clip guard.
- Clip guard: no "cap" mode (there is no browser volume to follow). After the oversampled soft
  clip, the same curve runs once more at the base rate: the down-filter rang up to +2 dB past it.
- One Drive control: 0 to 24 dB for saturators, tubes stop at 5 dB.
- Hosts show their generic parameter panel; there is no custom editor yet.

## Building

The tube curves come from the extension's `tube.js`; after it changes:

    node tools/gen-curves.mjs ../bae-github/tube.js

Test, benchmark, build (bundle lands in `target/bundled/BAE.vst3`):

    cargo test --release
    cargo test --release bench -- --ignored --nocapture
    cargo xtask bundle bae_vst --release

Releases: push a `v*` tag. `.github/workflows/release.yml` runs the self-checks on Windows and
an Intel Mac, which also compiles the Apple Silicon version. If all pass, it signs the two Mac plugins with
ETA's certificate, "ETA Audio 2026", and attaches three zips to the tag's release:
`windows-x64`, `macOS-intel` and `macOS-apple-silicon`. Versions up to 0.1.1 have one
`macOS-universal` zip instead of the two Mac ones.

The built plugin is GPLv3: nih-plug's VST3 support links the GPLv3 vst3-sys bindings.
