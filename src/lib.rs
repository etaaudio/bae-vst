// SPDX-License-Identifier: MPL-2.0
// BAE. Copyright (C) 2026 ETA Audio LLC.
//
// lib.rs: BAE's Tone chain as a VST3 plugin. Host parameters in, dsp.rs does the sound.
// ponytail: no editor; hosts draw their generic parameter panel. Add one (nih_plug_vizia/egui) when wanted.

use nih_plug::prelude::*;
use std::num::NonZeroU32;
use std::sync::Arc;

pub mod dsp;
use dsp::{Dsp, Feed, Harm, Sat, Settings};

#[derive(Enum, PartialEq, Clone, Copy)]
enum HarmP {
    Off,
    #[name = "300B"] T300b,
    #[name = "845"] T845,
    #[name = "6SN7"] T6sn7,
    #[name = "12AU7"] T12au7,
    Tape,
    Vinyl,
    Custom,
    #[name = "Saturator: soft"] Soft,
    #[name = "Saturator: hard"] Hard,
    #[name = "Saturator: asymmetric"] Asym,
    #[name = "Saturator: gentle"] Gentle,
}

#[derive(Enum, PartialEq, Clone, Copy)]
enum FeedP { Off, Light, Medium, Strong, Custom, Mono, Resistor }

#[derive(Enum, PartialEq, Clone, Copy)]
enum OsP {
    #[name = "Off (1x)"] X1,
    #[name = "2x"] X2,
    #[name = "4x"] X4,
    #[name = "8x"] X8,
    #[name = "16x"] X16,
}

#[derive(Params)]
struct BaeParams {
    #[id = "gain"] gain: FloatParam,
    #[id = "bmode"] bmode: BoolParam,
    #[id = "bmode_hz"] bmode_hz: IntParam,
    #[id = "bmode_db"] bmode_db: IntParam,
    #[id = "harm"] harm: EnumParam<HarmP>,
    #[id = "drive"] drive: FloatParam,
    #[id = "mix"] mix: FloatParam,
    #[id = "hp"] hp: FloatParam,
    #[id = "h2"] h2: IntParam,
    #[id = "h3"] h3: IntParam,
    #[id = "h4"] h4: IntParam,
    #[id = "h5"] h5: IntParam,
    #[id = "h6"] h6: IntParam,
    #[id = "p2"] p2: BoolParam,
    #[id = "p3"] p3: BoolParam,
    #[id = "p4"] p4: BoolParam,
    #[id = "p5"] p5: BoolParam,
    #[id = "p6"] p6: BoolParam,
    #[id = "feed"] feed: EnumParam<FeedP>,
    #[id = "feed_db"] feed_db: FloatParam,
    #[id = "feed_hz"] feed_hz: FloatParam,
    #[id = "feed_us"] feed_us: FloatParam,
    #[id = "feed_res"] feed_res: FloatParam,
    #[id = "feed_src"] feed_src: FloatParam,
    #[id = "guard"] guard: BoolParam,
    #[id = "os"] os: EnumParam<OsP>,
}

fn level(name: &str, db: i32) -> IntParam {
    IntParam::new(format!("Custom {name} harmonic"), db, IntRange::Linear { min: -130, max: -10 })
        .with_unit(" dB")
}

impl Default for BaeParams {
    fn default() -> Self {
        let lin = |min, max| FloatRange::Linear { min, max };
        BaeParams {
            gain: FloatParam::new("Gain", 0.0, lin(-20.0, 20.0)).with_unit(" dB").with_step_size(0.5),
            bmode: BoolParam::new("B-Mode", false),
            bmode_hz: IntParam::new("B-Mode frequency", 20, IntRange::Linear { min: 5, max: 500 }).with_unit(" Hz"),
            bmode_db: IntParam::new("B-Mode amount", 12, IntRange::Linear { min: -12, max: 12 }).with_unit(" dB"),
            harm: EnumParam::new("Harmonics", HarmP::Off),
            drive: FloatParam::new("Drive (tubes up to 5)", 0.0, lin(0.0, 24.0)).with_unit(" dB").with_step_size(0.5),
            mix: FloatParam::new("Harmonics mix", 100.0, lin(0.0, 100.0)).with_unit(" %").with_step_size(1.0),
            hp: FloatParam::new("Saturator high-pass", 150.0, FloatRange::Skewed { min: 60.0, max: 1200.0, factor: FloatRange::skew_factor(-1.0) })
                .with_unit(" Hz").with_step_size(1.0),
            h2: level("2nd", -40),
            h3: level("3rd", -58),
            h4: level("4th", -73),
            h5: level("5th", -86),
            h6: level("6th", -98),
            p2: BoolParam::new("Flip 2nd", false),
            p3: BoolParam::new("Flip 3rd", false),
            p4: BoolParam::new("Flip 4th", false),
            p5: BoolParam::new("Flip 5th", false),
            p6: BoolParam::new("Flip 6th", false),
            feed: EnumParam::new("Crossfeed", FeedP::Off),
            feed_db: FloatParam::new("Crossfeed level (Custom)", 6.0, lin(1.0, 15.0)).with_unit(" dB").with_step_size(0.5),
            feed_hz: FloatParam::new("Crossfeed cutoff (Custom)", 700.0, lin(300.0, 2000.0)).with_unit(" Hz").with_step_size(10.0),
            feed_us: FloatParam::new("Crossfeed delay (Custom)", 280.0, lin(100.0, 700.0)).with_unit(" µs").with_step_size(10.0),
            feed_res: FloatParam::new("Resistor (log10 Ω)", 6.0, lin(0.0, 6.0)).with_step_size(0.1),
            feed_src: FloatParam::new("Source impedance (log10 Ω)", 0.0, lin(-1.0, 3.0)).with_step_size(0.1),
            guard: BoolParam::new("Clip guard", true),
            os: EnumParam::new("Oversampling", OsP::X4),
        }
    }
}

struct Bae {
    params: Arc<BaeParams>,
    dsp: Dsp,
}

impl Default for Bae {
    fn default() -> Self {
        Bae { params: Arc::new(BaeParams::default()), dsp: Dsp::new(48000.0) }
    }
}

impl Bae {
    fn settings(&self) -> Settings {
        let p = &self.params;
        let flip = |b: &BoolParam| if b.value() { -1.0 } else { 1.0 };
        Settings {
            gain_db: p.gain.value(),
            bmode: p.bmode.value(),
            bmode_hz: p.bmode_hz.value() as f32,
            bmode_db: p.bmode_db.value() as f32,
            harm: match p.harm.value() {
                HarmP::Off => Harm::Off,
                HarmP::T300b => Harm::Tube(0),
                HarmP::T845 => Harm::Tube(1),
                HarmP::T6sn7 => Harm::Tube(2),
                HarmP::T12au7 => Harm::Tube(3),
                HarmP::Tape => Harm::Tube(4),
                HarmP::Vinyl => Harm::Tube(5),
                HarmP::Custom => Harm::Custom,
                HarmP::Soft => Harm::Sat(Sat::Soft),
                HarmP::Hard => Harm::Sat(Sat::Hard),
                HarmP::Asym => Harm::Sat(Sat::Asym),
                HarmP::Gentle => Harm::Sat(Sat::Gentle),
            },
            drive_db: p.drive.value(),
            mix: p.mix.value() / 100.0,
            hp_hz: p.hp.value(),
            levels: [&p.h2, &p.h3, &p.h4, &p.h5, &p.h6].map(|h| h.value() as f32),
            phases: [&p.p2, &p.p3, &p.p4, &p.p5, &p.p6].map(flip),
            feed: match p.feed.value() {
                FeedP::Off => Feed::Off,
                FeedP::Light => Feed::Light,
                FeedP::Medium => Feed::Medium,
                FeedP::Strong => Feed::Strong,
                FeedP::Custom => Feed::Custom,
                FeedP::Mono => Feed::Mono,
                FeedP::Resistor => Feed::Resistor,
            },
            feed_db: p.feed_db.value(),
            feed_hz: p.feed_hz.value(),
            feed_us: p.feed_us.value(),
            feed_res: p.feed_res.value(),
            feed_src: p.feed_src.value(),
            guard: p.guard.value(),
            os: p.os.value() as usize,
        }
    }
}

impl Plugin for Bae {
    const NAME: &'static str = "BAE";
    const VENDOR: &'static str = "ETA Audio";
    const URL: &'static str = "https://bestaudioenhancer.com";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: NonZeroU32::new(2),
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn initialize(&mut self, _: &AudioIOLayout, config: &BufferConfig, _: &mut impl InitContext<Self>) -> bool {
        self.dsp = Dsp::new(config.sample_rate);
        self.dsp.set(&self.settings());
        self.dsp.reset();
        true
    }

    fn reset(&mut self) {
        self.dsp.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut AuxiliaryBuffers, _: &mut impl ProcessContext<Self>) -> ProcessStatus {
        self.dsp.set(&self.settings());
        if let [l, r] = buffer.as_slice() {
            self.dsp.process(l, r);
        }
        ProcessStatus::Normal
    }
}

impl Vst3Plugin for Bae {
    const VST3_CLASS_ID: [u8; 16] = *b"ETAAudioBAETone1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Distortion, Vst3SubCategory::Spatial];
}

nih_export_vst3!(Bae);
