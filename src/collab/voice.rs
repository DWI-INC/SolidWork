//! Talking to each other: microphone → echo and noise removed → Opus → host → jitter buffer →
//! loudspeaker. The microphone is open only while it is switched on and not muted; nothing is
//! stored anywhere.

use super::proto::Speech;
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unsafe_libopus as opus;

/// Everything inside runs at this rate, one channel.
pub const RATE: u32 = 48_000;
/// ten milliseconds, the step of the processing
pub const STEP: usize = 480;
/// twenty milliseconds, one packet
pub const FRAME: usize = 960;

// ------------------------------------------------------------------ Opus

pub struct Encoder(*mut opus::OpusEncoder);
pub struct Decoder(*mut opus::OpusDecoder);
// each is used by one thread at a time; the state holds no reference to a thread
unsafe impl Send for Encoder {}
unsafe impl Send for Decoder {}

impl Encoder {
    pub fn new() -> Result<Encoder, String> {
        let mut e = 0;
        // SAFETY: plain values and a valid place for the error
        let p = unsafe { opus::opus_encoder_create(RATE as i32, 1, opus::OPUS_APPLICATION_VOIP, &mut e) };
        if p.is_null() || e != opus::OPUS_OK {
            return Err(format!("Opus {e}"));
        }
        let c = Encoder(p);
        for (k, v) in [(opus::OPUS_SET_BITRATE_REQUEST, 32_000), (opus::OPUS_SET_INBAND_FEC_REQUEST, 1), (opus::OPUS_SET_PACKET_LOSS_PERC_REQUEST, 10), (opus::OPUS_SET_COMPLEXITY_REQUEST, 5), (opus::OPUS_SET_SIGNAL_REQUEST, opus::OPUS_SIGNAL_VOICE)] {
            // SAFETY: the encoder is alive; these requests take one i32
            unsafe { opus::opus_encoder_ctl!(c.0, k, v) };
        }
        Ok(c)
    }
    pub fn encode(&mut self, pcm: &[f32; FRAME]) -> Result<Vec<u8>, String> {
        let mut b = [0u8; 1000];
        // SAFETY: both buffers have the lengths given
        let n = unsafe { opus::opus_encode_float(self.0, pcm.as_ptr(), FRAME as i32, b.as_mut_ptr(), b.len() as i32) };
        if n < 0 {
            return Err(format!("Opus {n}"));
        }
        Ok(b[..n as usize].to_vec())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_encoder_create, freed once
        unsafe { opus::opus_encoder_destroy(self.0) }
    }
}

impl Decoder {
    pub fn new() -> Result<Decoder, String> {
        let mut e = 0;
        // SAFETY: as for the encoder
        let p = unsafe { opus::opus_decoder_create(RATE as i32, 1, &mut e) };
        if p.is_null() || e != opus::OPUS_OK {
            return Err(format!("Opus {e}"));
        }
        Ok(Decoder(p))
    }
    /// One packet; None: it is lost and gets concealed. `fec`: `data` is the packet after the
    /// lost one, which carries a coarse copy of it.
    pub fn decode(&mut self, data: Option<&[u8]>, fec: bool, out: &mut [f32; FRAME]) -> bool {
        let (p, n) = match data {
            Some(d) if !d.is_empty() => (d.as_ptr(), d.len() as i32),
            _ => (std::ptr::null(), 0),
        };
        // SAFETY: `out` holds FRAME samples of one channel; the packet is read within its length
        let n = unsafe { opus::opus_decode_float(self.0, p, n, out.as_mut_ptr(), FRAME as i32, fec as i32) };
        if n != FRAME as i32 {
            out[n.max(0) as usize..].fill(0.0);
        }
        n >= 0
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_decoder_create, freed once
        unsafe { opus::opus_decoder_destroy(self.0) }
    }
}

// ------------------------------------------------------------------ jitter buffer

#[derive(Debug, PartialEq)]
pub enum Pop {
    /// nobody speaks
    Quiet,
    Packet(Vec<u8>),
    /// lost, but the following packet helps out
    Fec(Vec<u8>),
    Lost,
}

/// Puts packets in order and gives them out evenly. The delay grows when packets come late and
/// shrinks again when they do not.
#[derive(Debug)]
pub struct Jitter {
    packets: BTreeMap<u32, (Vec<u8>, bool)>,
    next: u32,
    playing: bool,
    /// packets kept back
    target: usize,
    /// pops without a packet in a row
    miss: u32,
    good: u32,
    /// pops with more in the buffer than needed
    full: u32,
    pub lost: u64,
    pub got: u64,
}

impl Default for Jitter {
    fn default() -> Self {
        Jitter { packets: BTreeMap::new(), next: 0, playing: false, target: 2, miss: 0, good: 0, full: 0, lost: 0, got: 0 }
    }
}

const MOST: usize = 10;

impl Jitter {
    pub fn push(&mut self, n: u32, data: Vec<u8>, end: bool) {
        if self.playing {
            let ahead = n.wrapping_sub(self.next) as i32;
            if ahead < 0 && ahead > -100 {
                // too late to be heard: more patience from now on
                self.target = (self.target + 1).min(MOST);
                return;
            }
            if !(-100..200).contains(&ahead) {
                self.packets.clear();
                self.playing = false;
            }
        } else if self.packets.keys().next().is_some_and(|f| n.abs_diff(*f) > 200) {
            self.packets.clear();
        }
        if self.packets.len() < 60 {
            self.packets.insert(n, (data, end));
        }
    }
    pub fn delay_ms(&self) -> usize {
        self.packets.len() * 20
    }
    pub fn pop(&mut self) -> Pop {
        if !self.playing {
            if self.packets.len() < self.target && !self.packets.values().any(|p| p.1) {
                // a word shorter than the delay still gets out, even if its end was lost
                self.miss += !self.packets.is_empty() as u32;
                if self.miss <= MOST as u32 {
                    return Pop::Quiet;
                }
            }
            let Some(f) = self.packets.keys().next() else { return Pop::Quiet };
            (self.next, self.playing, self.miss, self.full) = (*f, true, 0, 0);
        }
        // the clocks of two computers differ a little, and waiting for late packets adds up
        if self.packets.len() > self.target + 1 {
            self.full += 1;
            if self.full > 50 || self.packets.len() > self.target + 8 {
                self.packets.remove(&self.next);
                self.next = self.next.wrapping_add(1);
                self.full = 0;
            }
        } else {
            self.full = 0;
        }
        if let Some((d, end)) = self.packets.remove(&self.next) {
            self.next = self.next.wrapping_add(1);
            self.miss = 0;
            self.got += 1;
            self.good += 1;
            if self.good > 500 {
                self.good = 0;
                self.target = (self.target - 1).max(2);
            }
            if end {
                self.playing = false;
            }
            return Pop::Packet(d);
        }
        self.good = 0;
        if let Some((d, _)) = self.packets.get(&self.next.wrapping_add(1)) {
            let d = d.clone();
            self.next = self.next.wrapping_add(1);
            self.lost += 1;
            return Pop::Fec(d);
        }
        self.miss += 1;
        if !self.packets.is_empty() {
            self.next = self.next.wrapping_add(1);
            self.lost += 1;
            return Pop::Lost;
        }
        if self.miss > 10 {
            // gone without a word
            self.playing = false;
            self.miss = 0;
            return Pop::Quiet;
        }
        Pop::Lost
    }
}

// ------------------------------------------------------------------ settings and state

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// microphone switched on by the person
    pub mic: bool,
    pub muted: bool,
    pub deaf: bool,
    /// only while the key is held
    pub push: bool,
    pub pushed: bool,
    pub input: Option<String>,
    pub output: Option<String>,
    pub mic_gain: f32,
    pub volume: f32,
    /// per person
    pub gains: HashMap<u16, f32>,
    pub noise: bool,
    pub echo: bool,
    /// level the microphone opens at (0..1)
    pub gate: f32,
    /// hear oneself, for trying the microphone; nothing is sent
    pub test: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mic: false, muted: false, deaf: false, push: false, pushed: false, input: None, output: None, mic_gain: 1.0, volume: 1.0, gains: HashMap::new(), noise: true, echo: true, gate: 0.02, test: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub mic_open: bool,
    /// 0..1
    pub level: f32,
    pub sending: bool,
    /// loudness of those who speak
    pub speakers: HashMap<u16, f32>,
    pub error: Option<String>,
    /// share of packets lost, longest buffer
    pub loss: f32,
    pub delay_ms: usize,
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// A loudness as shown and compared: -60 dB … 0 dB on 0 … 1.
fn loud(r: f32) -> f32 {
    ((20.0 * r.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

struct Speaker {
    j: Jitter,
    dec: Decoder,
    /// second half of the decoded packet
    rest: Option<[f32; STEP]>,
    level: f32,
    fade: f32,
    last: Instant,
}

/// The processing without any device: ten milliseconds in, ten milliseconds out.
pub struct Engine {
    apm: AudioProcessing,
    enc: Encoder,
    set: Settings,
    speakers: HashMap<u16, Speaker>,
    buf: Vec<f32>,
    /// what was said just before the microphone opened
    before: VecDeque<Vec<f32>>,
    n: u32,
    open: bool,
    hang: u32,
    own: VecDeque<f32>,
    level: f32,
}

fn processing(s: &Settings) -> Config {
    Config {
        high_pass_filter: Some(HighPassFilter::default()),
        echo_canceller: s.echo.then(EchoCanceller::default),
        noise_suppression: s.noise.then(NoiseSuppression::default),
        gain_controller2: Some(GainController2 { adaptive_digital: Some(AdaptiveDigital::default()), ..Default::default() }),
        ..Default::default()
    }
}

impl Engine {
    pub fn new(set: Settings) -> Result<Engine, String> {
        let apm = AudioProcessing::builder().config(processing(&set)).capture_config(StreamConfig::new(RATE, 1)).render_config(StreamConfig::new(RATE, 1)).build();
        Ok(Engine { apm, enc: Encoder::new()?, set, speakers: HashMap::new(), buf: vec![], before: VecDeque::new(), n: 0, open: false, hang: 0, own: VecDeque::new(), level: 0.0 })
    }
    pub fn set(&mut self, s: &Settings) {
        if (s.noise, s.echo) != (self.set.noise, self.set.echo) {
            self.apm.apply_config(processing(s));
        }
        self.set = s.clone();
    }

    /// Takes ten milliseconds of the microphone and gives the packets to send.
    pub fn capture(&mut self, mic: &[f32], out: &mut Vec<Vec<u8>>) {
        let src: Vec<f32> = mic.iter().map(|v| (v * self.set.mic_gain).clamp(-1.0, 1.0)).collect();
        let mut clean = vec![0.0f32; STEP];
        if self.apm.process_capture_f32(&[&src], &mut [&mut clean]).is_err() {
            clean.copy_from_slice(&src);
        }
        self.buf.extend(&clean);
        if self.set.test {
            self.own.extend(&clean);
            while self.own.len() > RATE as usize / 5 {
                self.own.pop_front();
            }
        }
        if self.buf.len() < FRAME {
            return;
        }
        let frame = std::mem::take(&mut self.buf);
        let l = loud(rms(&frame));
        self.level = l.max(self.level * 0.8);
        let want = if self.set.push {
            self.set.pushed
        } else {
            // opens at the threshold, stays open a little below it and for 300 ms more
            if l > self.gate() || self.open && l > self.gate() * 0.8 {
                self.hang = 15;
            } else {
                self.hang = self.hang.saturating_sub(1);
            }
            self.hang > 0
        };
        let want = want && !self.set.muted && !self.set.test;
        if want {
            if !self.open {
                // the start of the first word
                for f in std::mem::take(&mut self.before) {
                    self.packet(&f, false, out);
                }
            }
            self.packet(&frame, false, out);
        } else {
            if self.open {
                self.packet(&frame, true, out);
            } else if !self.set.push && !self.set.muted {
                self.before.push_back(frame);
                if self.before.len() > 2 {
                    self.before.pop_front();
                }
            }
        }
        self.open = want;
    }
    /// The threshold on the scale of `loud`.
    fn gate(&self) -> f32 {
        loud(self.set.gate.max(1e-4))
    }
    /// The microphone was closed: whoever listens knows this was the end.
    pub fn stop(&mut self, out: &mut Vec<Vec<u8>>) {
        if self.open {
            self.packet(&[0.0; FRAME], true, out);
        }
        self.open = false;
        self.hang = 0;
        self.level = 0.0;
        self.buf.clear();
        self.before.clear();
        self.own.clear();
    }
    fn packet(&mut self, f: &[f32], end: bool, out: &mut Vec<Vec<u8>>) {
        let Ok(f) = <&[f32; FRAME]>::try_from(f) else { return };
        if let Ok(data) = self.enc.encode(f) {
            self.n = self.n.wrapping_add(1);
            out.push(Speech { who: 0, n: self.n, end, data: &data }.pack());
        }
    }

    /// A packet from the host.
    pub fn receive(&mut self, b: &[u8]) {
        let Some(s) = Speech::read(b) else { return };
        if self.speakers.len() >= 64 && !self.speakers.contains_key(&s.who) {
            return;
        }
        if let std::collections::hash_map::Entry::Vacant(e) = self.speakers.entry(s.who) {
            let Ok(dec) = Decoder::new() else { return };
            e.insert(Speaker { j: Jitter::default(), dec, rest: None, level: 0.0, fade: 1.0, last: Instant::now() });
        }
        let p = self.speakers.get_mut(&s.who).unwrap();
        p.last = Instant::now();
        p.j.push(s.n, s.data.to_vec(), s.end);
    }

    /// Ten milliseconds for the loudspeaker.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for (who, s) in &mut self.speakers {
            let half = match s.rest.take() {
                Some(r) => r,
                None => {
                    let mut f = [0.0f32; FRAME];
                    let heard = match s.j.pop() {
                        Pop::Quiet => {
                            s.level *= 0.7;
                            continue;
                        }
                        Pop::Packet(d) => {
                            s.fade = 1.0;
                            s.dec.decode(Some(&d), false, &mut f)
                        }
                        Pop::Fec(d) => s.dec.decode(Some(&d), true, &mut f),
                        Pop::Lost => {
                            let ok = s.dec.decode(None, false, &mut f);
                            s.fade *= 0.8;
                            f.iter_mut().for_each(|v| *v *= s.fade);
                            ok
                        }
                    };
                    if !heard {
                        f.fill(0.0);
                    }
                    s.level = loud(rms(&f)).max(s.level * 0.8);
                    s.rest = f[STEP..].try_into().ok();
                    f[..STEP].try_into().unwrap()
                }
            };
            let g = self.set.gains.get(who).copied().unwrap_or(1.0) * self.set.volume;
            if !self.set.deaf {
                out.iter_mut().zip(half).for_each(|(o, v)| *o += v * g);
            }
        }
        if self.set.test && self.own.len() > STEP {
            out.iter_mut().for_each(|o| *o += self.own.pop_front().unwrap_or(0.0));
        }
        // several at once do not crackle
        for v in out.iter_mut() {
            let a = v.abs();
            if a > 0.8 {
                *v = v.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh());
            }
        }
        self.speakers.retain(|_, s| s.last.elapsed() < Duration::from_secs(120));
        if self.set.echo {
            let src = out.to_vec();
            let mut same = vec![0.0f32; STEP];
            let _ = self.apm.process_render_f32(&[&src], &mut [&mut same]);
        }
    }

    pub fn status(&self) -> Status {
        let (l, g) = self.speakers.values().fold((0, 0), |(l, g), s| (l + s.j.lost, g + s.j.got));
        Status {
            mic_open: false,
            level: self.level,
            sending: self.open,
            speakers: self.speakers.iter().filter(|(_, s)| s.level > 0.05).map(|(k, s)| (*k, s.level)).collect(),
            error: None,
            loss: if l + g > 0 { l as f32 / (l + g) as f32 } else { 0.0 },
            delay_ms: self.speakers.values().map(|s| s.j.delay_ms()).max().unwrap_or(0),
        }
    }
}

// ------------------------------------------------------------------ between threads and rates

/// One writer, one reader, no lock: the sound card's thread must never wait.
pub struct Ring {
    b: Vec<AtomicU32>,
    w: AtomicUsize,
    r: AtomicUsize,
}

impl Ring {
    pub fn new(n: usize) -> Arc<Ring> {
        Arc::new(Ring { b: (0..n.next_power_of_two()).map(|_| AtomicU32::new(0)).collect(), w: AtomicUsize::new(0), r: AtomicUsize::new(0) })
    }
    pub fn len(&self) -> usize {
        self.w.load(Acquire).wrapping_sub(self.r.load(Acquire))
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// False when there was no room: the sample is dropped.
    pub fn push(&self, v: f32) -> bool {
        let w = self.w.load(Relaxed);
        if w.wrapping_sub(self.r.load(Acquire)) >= self.b.len() {
            return false;
        }
        self.b[w & (self.b.len() - 1)].store(v.to_bits(), Relaxed);
        self.w.store(w.wrapping_add(1), Release);
        true
    }
    pub fn pop(&self) -> Option<f32> {
        let r = self.r.load(Relaxed);
        if self.w.load(Acquire) == r {
            return None;
        }
        let v = f32::from_bits(self.b[r & (self.b.len() - 1)].load(Relaxed));
        self.r.store(r.wrapping_add(1), Release);
        Some(v)
    }
}

const TAPS: usize = 32;
const PHASES: usize = 512;

/// Changes the sample rate with a windowed sinc filter.
pub struct Resampler {
    step: f64,
    pos: f64,
    hist: Vec<f32>,
    table: Vec<f32>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let cut = (to as f64 / from as f64).min(1.0) * 0.95;
        let mut table = vec![0.0f32; if from == to { 0 } else { TAPS * PHASES }];
        for (p, row) in table.chunks_mut(TAPS).enumerate() {
            let frac = p as f64 / PHASES as f64;
            let mut sum = 0.0;
            for (i, t) in row.iter_mut().enumerate() {
                let x = i as f64 - (TAPS / 2 - 1) as f64 - frac;
                let s = if x.abs() < 1e-9 { cut } else { (std::f64::consts::PI * x * cut).sin() / (std::f64::consts::PI * x) };
                let w = 0.5 + 0.5 * (std::f64::consts::PI * x / (TAPS / 2) as f64).cos();
                *t = (s * w) as f32;
                sum += *t;
            }
            row.iter_mut().for_each(|t| *t /= sum);
        }
        Resampler { step: from as f64 / to as f64, pos: 0.0, hist: vec![0.0; if from == to { 0 } else { TAPS / 2 }], table }
    }
    pub fn run(&mut self, x: &[f32], mut out: impl FnMut(f32)) {
        if self.table.is_empty() {
            return x.iter().for_each(|v| out(*v));
        }
        self.hist.extend(x);
        while (self.pos as usize) + TAPS <= self.hist.len() {
            let i = self.pos as usize;
            let p = (((self.pos - i as f64) * PHASES as f64) as usize).min(PHASES - 1);
            let row = &self.table[p * TAPS..][..TAPS];
            out(self.hist[i..i + TAPS].iter().zip(row).map(|(a, b)| a * b).sum());
            self.pos += self.step;
        }
        let done = (self.pos as usize).min(self.hist.len());
        self.hist.drain(..done);
        self.pos -= done as f64;
    }
}

// ------------------------------------------------------------------ devices

/// Where sound comes from and goes to.
#[derive(Clone)]
pub enum Audio {
    System,
    /// For tests: samples at 48 kHz are taken from and put into these.
    Buffers { mic: Arc<Mutex<VecDeque<f32>>>, out: Arc<Mutex<Vec<f32>>> },
}

/// Names of the inputs and outputs. May take a moment; not for the window's thread.
pub fn devices() -> (Vec<String>, Vec<String>) {
    use cpal::traits::{DeviceTrait, HostTrait};
    let h = cpal::default_host();
    let name = |d: cpal::Device| d.description().ok().map(|n| n.name().to_string());
    let i = h.input_devices().map(|l| l.filter_map(name).collect()).unwrap_or_default();
    let o = h.output_devices().map(|l| l.filter_map(name).collect()).unwrap_or_default();
    (i, o)
}

struct Line {
    _stream: cpal::Stream,
    ring: Arc<Ring>,
    rate: u32,
    broken: Arc<AtomicBool>,
    /// the device this is, to notice another default
    name: String,
}

fn pick(input: bool, want: &Option<String>) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let h = cpal::default_host();
    let named = want.as_ref().and_then(|w| {
        let is = |d: &cpal::Device| d.description().is_ok_and(|n| n.name() == w);
        if input {
            h.input_devices().ok()?.find(is)
        } else {
            h.output_devices().ok()?.find(is)
        }
    });
    // a device that was unplugged: the usual one instead
    named.or_else(|| if input { h.default_input_device() } else { h.default_output_device() })
}

fn explain(input: bool, e: impl std::fmt::Display) -> String {
    let t = e.to_string();
    if input && t.to_lowercase().contains("permission") {
        return "SolidWork darf das Mikrofon nicht benutzen. Das lässt sich in den Systemeinstellungen unter „Datenschutz“ erlauben.".into();
    }
    format!("{}: {t}", if input { "Mikrofon" } else { "Lautsprecher" })
}

fn open(input: bool, want: &Option<String>) -> Result<Line, String> {
    use cpal::traits::{DeviceTrait, StreamTrait};
    use cpal::SampleFormat as F;
    let d = pick(input, want).ok_or(if input { "Kein Mikrofon gefunden." } else { "Kein Lautsprecher gefunden." })?;
    let name = d.description().map(|n| n.name().to_string()).unwrap_or_default();
    let c = if input { d.default_input_config() } else { d.default_output_config() }.map_err(|e| explain(input, e))?;
    let (f, c) = (c.sample_format(), cpal::StreamConfig::from(c));
    let ring = Ring::new(c.sample_rate as usize);
    let broken = Arc::new(AtomicBool::new(false));
    macro_rules! build {
        ($t:ty) => {
            if input { hear::<$t>(&d, c, ring.clone(), broken.clone()) } else { play::<$t>(&d, c, ring.clone(), broken.clone()) }
        };
    }
    let s = match f {
        F::F32 => build!(f32),
        F::I16 => build!(i16),
        F::U16 => build!(u16),
        F::I32 => build!(i32),
        F::I8 => build!(i8),
        F::U8 => build!(u8),
        F::F64 => build!(f64),
        f => return Err(explain(input, format!("Format {f} wird nicht unterstützt"))),
    }
    .map_err(|e| explain(input, e))?;
    s.play().map_err(|e| explain(input, e))?;
    Ok(Line { _stream: s, ring, rate: c.sample_rate, broken, name })
}

fn hear<T>(d: &cpal::Device, c: cpal::StreamConfig, ring: Arc<Ring>, broken: Arc<AtomicBool>) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;
    use cpal::Sample;
    let n = c.channels.max(1) as usize;
    d.build_input_stream(
        c,
        move |x: &[T], _: &cpal::InputCallbackInfo| {
            for f in x.chunks(n) {
                ring.push(f.iter().map(|v| f32::from_sample(*v)).sum::<f32>() / n as f32);
            }
        },
        move |e| failed(&e, &broken),
        Some(Duration::from_secs(3)),
    )
}

fn play<T>(d: &cpal::Device, c: cpal::StreamConfig, ring: Arc<Ring>, broken: Arc<AtomicBool>) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    use cpal::traits::DeviceTrait;
    let n = c.channels.max(1) as usize;
    d.build_output_stream(
        c,
        move |x: &mut [T], _: &cpal::OutputCallbackInfo| {
            for f in x.chunks_mut(n) {
                let v = T::from_sample(ring.pop().unwrap_or(0.0));
                f.fill(v);
            }
        },
        move |e| failed(&e, &broken),
        Some(Duration::from_secs(3)),
    )
}

/// A short dropout is no reason to open the device again.
fn failed(e: &cpal::Error, broken: &AtomicBool) {
    if !matches!(e.kind(), cpal::ErrorKind::Xrun) {
        broken.store(true, Relaxed);
    }
}

// ------------------------------------------------------------------ the thread

pub struct Voice {
    pub settings: Arc<Mutex<Settings>>,
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Voice {
    /// `send` gets each packet, `rx` brings those of the others.
    pub fn start(set: Settings, audio: Audio, rx: Receiver<Vec<u8>>, send: impl Fn(Vec<u8>) + Send + 'static) -> Result<Voice, String> {
        let settings = Arc::new(Mutex::new(set.clone()));
        let status: Arc<Mutex<Status>> = Default::default();
        let stop = Arc::new(AtomicBool::new(false));
        let mut e = Engine::new(set)?;
        let (s, t, q) = (settings.clone(), status.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("collab-voice".into())
            .spawn(move || match audio {
                Audio::System => system(&mut e, &s, &t, &q, &rx, &send),
                Audio::Buffers { mic, out } => buffers(&mut e, &s, &t, &q, &rx, &send, &mic, &out),
            })
            .map_err(|e| e.to_string())?;
        Ok(Voice { settings, status, stop, thread: Some(thread) })
    }
    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }
    pub fn change(&self, f: impl FnOnce(&mut Settings)) {
        f(&mut lock(&self.settings));
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A channel for `Client::voice_in`.
pub fn channel() -> (Sender<Vec<u8>>, Receiver<Vec<u8>>) {
    std::sync::mpsc::channel()
}

fn system(e: &mut Engine, set: &Mutex<Settings>, status: &Mutex<Status>, stop: &AtomicBool, rx: &Receiver<Vec<u8>>, send: &dyn Fn(Vec<u8>)) {
    let (mut mic, mut spk): (Option<(Line, Resampler)>, Option<(Line, Resampler)>) = (None, None);
    let mut mic_err: Option<String> = None;
    let mut spk_err: Option<String> = None;
    let (mut mic_try, mut spk_try) = (Instant::now(), Instant::now());
    let mut look = Instant::now();
    let mut heard = Instant::now();
    let mut now = lock(set).clone();
    let mut inbuf: VecDeque<f32> = VecDeque::new();
    let mut packets = vec![];
    let mut tick = Instant::now();
    while !stop.load(Relaxed) {
        let s = lock(set).clone();
        if s != now {
            if s.input != now.input {
                mic = None;
                mic_try = Instant::now();
            }
            if s.output != now.output {
                spk = None;
                spk_try = Instant::now();
            }
            e.set(&s);
            now = s;
        }
        // the microphone is closed whenever nobody could hear it
        let want = now.mic && (!now.muted || now.test);
        if !want && mic.take().is_some() {
            e.stop(&mut packets);
            inbuf.clear();
            mic_err = None;
        }
        if mic.as_ref().is_some_and(|m| m.0.broken.load(Relaxed)) {
            mic = None;
        }
        if want && mic.is_none() && Instant::now() >= mic_try {
            mic_try = Instant::now() + Duration::from_secs(2);
            match open(true, &now.input) {
                Ok(l) => {
                    let r = Resampler::new(l.rate, RATE);
                    mic = Some((l, r));
                    mic_err = None;
                    heard = Instant::now();
                }
                Err(e) => mic_err = Some(e),
            }
        }
        if spk.as_ref().is_some_and(|m| m.0.broken.load(Relaxed)) {
            spk = None;
        }
        if spk.is_none() && Instant::now() >= spk_try {
            spk_try = Instant::now() + Duration::from_secs(2);
            match open(false, &now.output) {
                Ok(l) => {
                    let r = Resampler::new(RATE, l.rate);
                    spk = Some((l, r));
                    spk_err = None;
                }
                Err(e) => spk_err = Some(e),
            }
        }
        if look.elapsed() > Duration::from_secs(5) {
            // headphones plugged in: follow the system
            look = Instant::now();
            use cpal::traits::DeviceTrait;
            let other = |input, l: &Line, want: &Option<String>| pick(input, want).and_then(|d| d.description().ok().map(|n| n.name() != l.name)).unwrap_or(false);
            if mic.as_ref().is_some_and(|m| other(true, &m.0, &now.input)) {
                (mic, mic_try) = (None, Instant::now());
            }
            if spk.as_ref().is_some_and(|m| other(false, &m.0, &now.output)) {
                (spk, spk_try) = (None, Instant::now());
            }
        }
        while let Ok(b) = rx.try_recv() {
            e.receive(&b);
        }
        if let Some((l, r)) = &mut mic {
            let x: Vec<f32> = std::iter::from_fn(|| l.ring.pop()).collect();
            if x.iter().any(|v| *v != 0.0) {
                heard = Instant::now();
                mic_err = None;
            } else if heard.elapsed() > Duration::from_secs(3) {
                mic_err = Some("Vom Mikrofon kommt kein Ton. Vielleicht ist SolidWork in den Systemeinstellungen unter „Datenschutz“ das Mikrofon nicht erlaubt.".into());
            }
            r.run(&x, |v| inbuf.push_back(v));
            while inbuf.len() >= STEP {
                let f: Vec<f32> = inbuf.drain(..STEP).collect();
                e.capture(&f, &mut packets);
            }
        }
        packets.drain(..).for_each(send);
        let mut f = [0.0f32; STEP];
        match &mut spk {
            // about forty milliseconds ahead of the loudspeaker
            Some((l, r)) => {
                while l.ring.len() < l.rate as usize / 25 {
                    e.render(&mut f);
                    r.run(&f, |v| {
                        l.ring.push(v);
                    });
                }
                tick = Instant::now();
            }
            // nothing to hear it with: packets must still be used up
            None => {
                while tick.elapsed() > Duration::from_millis(10) {
                    tick += Duration::from_millis(10);
                    e.render(&mut f);
                }
            }
        }
        let mut st = e.status();
        st.mic_open = mic.is_some();
        st.error = mic_err.clone().or_else(|| spk_err.clone());
        *lock(status) = st;
        // nothing going on: no need to look two hundred times a second
        std::thread::sleep(Duration::from_millis(5));
    }
    e.stop(&mut packets);
    packets.drain(..).for_each(send);
}

#[allow(clippy::too_many_arguments)]
fn buffers(e: &mut Engine, set: &Mutex<Settings>, status: &Mutex<Status>, stop: &AtomicBool, rx: &Receiver<Vec<u8>>, send: &dyn Fn(Vec<u8>), mic: &Mutex<VecDeque<f32>>, out: &Mutex<Vec<f32>>) {
    let mut t = Instant::now();
    let mut packets = vec![];
    let mut open = false;
    while !stop.load(Relaxed) {
        let s = lock(set).clone();
        e.set(&s);
        while let Ok(b) = rx.try_recv() {
            e.receive(&b);
        }
        while t.elapsed() >= Duration::from_millis(10) {
            t += Duration::from_millis(10);
            let want = s.mic && (!s.muted || s.test);
            if want {
                let mut m = lock(mic);
                let f: Vec<f32> = (0..STEP).map(|_| m.pop_front().unwrap_or(0.0)).collect();
                drop(m);
                e.capture(&f, &mut packets);
            } else if open {
                e.stop(&mut packets);
            }
            open = want;
            let mut f = [0.0f32; STEP];
            e.render(&mut f);
            lock(out).extend(f);
        }
        packets.drain(..).for_each(send);
        *lock(status) = Status { mic_open: open, ..e.status() };
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, n: usize, at: usize) -> Vec<f32> {
        (0..n).map(|i| 0.3 * ((at + i) as f32 * hz * std::f32::consts::TAU / RATE as f32).sin()).collect()
    }
    /// How much of a frequency is in the signal, 0..1.
    fn has(x: &[f32], hz: f32) -> f32 {
        let (mut a, mut b) = (0.0f64, 0.0f64);
        for (i, v) in x.iter().enumerate() {
            let w = i as f64 * hz as f64 * std::f64::consts::TAU / RATE as f64;
            a += *v as f64 * w.cos();
            b += *v as f64 * w.sin();
        }
        let e: f64 = x.iter().map(|v| (*v as f64).powi(2)).sum();
        ((a * a + b * b) * 2.0 / (x.len() as f64 * e.max(1e-12))) as f32
    }

    #[test]
    fn opus_keeps_the_tone_and_bridges_gaps() {
        let (mut e, mut d) = (Encoder::new().unwrap(), Decoder::new().unwrap());
        let mut out = vec![];
        for i in 0..50 {
            let p = e.encode(&tone(440.0, FRAME, i * FRAME).try_into().unwrap()).unwrap();
            assert!(p.len() < 300, "{}", p.len());
            let mut f = [0.0; FRAME];
            assert!(d.decode((i % 10 != 9).then_some(&p), false, &mut f));
            out.extend(f);
        }
        assert!(has(&out[FRAME * 10..FRAME * 19], 440.0) > 0.9);
        assert!(rms(&out[FRAME * 19..FRAME * 20]) > 0.02, "die Lücke wird überbrückt");
        // rubbish does no harm
        let mut f = [0.0; FRAME];
        for i in 0..500usize {
            let b: Vec<u8> = (0..i % 97).map(|k| (i * 31 + k * 17) as u8).collect();
            d.decode(Some(&b), i % 2 == 0, &mut f);
        }
    }

    #[test]
    fn the_buffer_orders_and_adapts() {
        let mut j = Jitter::default();
        j.push(2, vec![2], false);
        assert_eq!(j.pop(), Pop::Quiet);
        j.push(1, vec![1], false);
        j.push(2, vec![2], false);
        assert_eq!((j.pop(), j.pop()), (Pop::Packet(vec![1]), Pop::Packet(vec![2])));
        // 3 is lost, 4 helps out
        j.push(4, vec![4], false);
        assert_eq!((j.pop(), j.pop()), (Pop::Fec(vec![4]), Pop::Packet(vec![4])));
        j.push(5, vec![5], true);
        assert_eq!((j.pop(), j.pop()), (Pop::Packet(vec![5]), Pop::Quiet));
        // late ones make it more patient
        let t = j.target;
        j.push(10, vec![], false);
        j.push(11, vec![], false);
        j.pop();
        j.pop();
        j.push(10, vec![], false);
        assert!(j.target > t);
        // the number runs over
        let mut j = Jitter::default();
        j.push(u32::MAX, vec![1], false);
        j.pop();
        for n in 0..5 {
            j.push(n, vec![n as u8], false);
        }
        assert!((0..8).map(|_| j.pop()).filter(|p| matches!(p, Pop::Packet(_))).count() >= 5);
    }

    #[test]
    fn a_delay_that_piled_up_goes_away_again() {
        let mut j = Jitter::default();
        for n in 0..12 {
            j.push(n, vec![], false);
        }
        for n in 12..800 {
            j.push(n, vec![], false);
            j.pop();
        }
        assert!(j.delay_ms() <= 80, "{}", j.delay_ms());
    }

    #[test]
    fn rates_are_changed_without_ringing() {
        for (a, b) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (48_000, 48_000), (96_000, 48_000)] {
            let mut r = Resampler::new(a, b);
            let mut out = vec![];
            for k in 0..100 {
                let n = a as usize / 100;
                let x: Vec<f32> = (0..n).map(|i| 0.5 * ((k * n + i) as f32 * 1000.0 * std::f32::consts::TAU / a as f32).sin()).collect();
                r.run(&x, |v| out.push(v));
            }
            assert!((out.len() as i64 - b as i64).abs() < 100, "{a}→{b}: {}", out.len());
            let y = &out[2000..out.len() - 100];
            let (mut p, mut q) = (0.0f64, 0.0f64);
            for (i, v) in y.iter().enumerate() {
                let w = i as f64 * 1000.0 * std::f64::consts::TAU / b as f64;
                p += *v as f64 * w.cos();
                q += *v as f64 * w.sin();
            }
            let pure = (p * p + q * q) * 2.0 / (y.len() as f64 * y.iter().map(|v| (*v as f64).powi(2)).sum::<f64>());
            assert!(pure > 0.999, "{a}→{b}: {pure}");
        }
    }

    /// Speech-like: a tone that comes and goes.
    fn say(e: &mut Engine, hz: f32, steps: std::ops::Range<usize>, out: &mut Vec<Vec<u8>>) {
        for i in steps {
            let on = i % 40 < 30;
            let f = if on { tone(hz, STEP, i * STEP) } else { vec![0.0; STEP] };
            e.capture(&f, out);
        }
    }

    #[test]
    fn only_what_is_said_is_sent() {
        let s = Settings { noise: false, echo: false, ..Default::default() };
        let mut e = Engine::new(s.clone()).unwrap();
        let mut p = vec![];
        for _ in 0..200 {
            e.capture(&[0.0; STEP], &mut p);
        }
        assert!(p.is_empty(), "Stille wird nicht gesendet");
        say(&mut e, 300.0, 0..200, &mut p);
        assert!(p.len() > 60, "{}", p.len());
        // muted: nothing at all
        e.set(&Settings { muted: true, ..s.clone() });
        p.clear();
        say(&mut e, 300.0, 200..300, &mut p);
        assert!(p.len() <= 1, "höchstens das Ende: {}", p.len());
        // only while the key is held
        e.set(&Settings { push: true, ..s.clone() });
        p.clear();
        say(&mut e, 300.0, 300..400, &mut p);
        assert!(p.is_empty());
        e.set(&Settings { push: true, pushed: true, ..s });
        say(&mut e, 300.0, 400..500, &mut p);
        assert!(p.len() >= 49);
        assert!(p.iter().all(|b| b.len() < 400));
    }

    #[test]
    fn two_speakers_are_mixed_and_can_be_turned_down() {
        let s = Settings { noise: false, echo: false, push: true, pushed: true, ..Default::default() };
        let (mut a, mut b) = (Engine::new(s.clone()).unwrap(), Engine::new(s.clone()).unwrap());
        let mut c = Engine::new(Settings { gains: [(2, 0.0)].into(), ..s.clone() }).unwrap();
        let mut d = Engine::new(s).unwrap();
        let (mut x, mut y) = (vec![], vec![]);
        let (mut p, mut q) = (vec![], vec![]);
        for i in 0..200 {
            a.capture(&tone(300.0, STEP, i * STEP), &mut p);
            b.capture(&tone(1100.0, STEP, i * STEP), &mut q);
            for (who, l) in [(1u16, &mut p), (2, &mut q)] {
                for b in l.drain(..) {
                    let z = Speech::read(&b).unwrap();
                    // one in twenty is lost
                    if z.n % 20 != 7 {
                        let b = Speech { who, ..z }.pack();
                        c.receive(&b);
                        d.receive(&b);
                    }
                }
            }
            let mut f = [0.0; STEP];
            c.render(&mut f);
            x.extend(f);
            d.render(&mut f);
            y.extend(f);
        }
        let n = 100 * STEP..;
        assert!(has(&x[n.clone()], 300.0) > 0.7, "{}", has(&x[n.clone()], 300.0));
        assert!(has(&x[n.clone()], 1100.0) < 0.01);
        assert!(has(&y[n.clone()], 300.0) > 0.2 && has(&y[n], 1100.0) > 0.2);
        assert_eq!(d.status().speakers.len(), 2);
        assert!(d.status().loss > 0.01);
    }

    #[test]
    fn ones_own_echo_is_removed() {
        // the loudspeaker's sound comes back into the microphone 40 ms later
        let run = |echo: bool| {
            let mut e = Engine::new(Settings { noise: false, echo, ..Default::default() }).unwrap();
            let mut other = Engine::new(Settings { noise: false, echo: false, push: true, pushed: true, ..Default::default() }).unwrap();
            let mut air: VecDeque<f32> = vec![0.0; STEP * 4].into();
            let mut x = 1u32;
            let mut noise = move || {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 16) as f32 / 65536.0 - 0.5
            };
            let mut p = vec![];
            let mut sent = 0;
            for i in 0..1200usize {
                let f: Vec<f32> = (0..STEP).map(|_| 0.4 * noise() * if i % 50 < 35 { 1.0 } else { 0.05 }).collect();
                other.capture(&f, &mut p);
                p.drain(..).for_each(|b| e.receive(&b));
                let mut f = [0.0; STEP];
                e.render(&mut f);
                air.extend(f.iter().map(|v| v * 0.5));
                let m: Vec<f32> = air.drain(..STEP).collect();
                let mut out = vec![];
                e.capture(&m, &mut out);
                if i > 600 {
                    sent += out.len();
                }
            }
            sent
        };
        let (with, without) = (run(true), run(false));
        assert!(without > 200 && with * 4 < without, "{with} statt {without}");
    }

    #[test]
    fn the_ring_passes_everything_on() {
        let r = Ring::new(1000);
        let w = r.clone();
        let t = std::thread::spawn(move || {
            for i in 0..200_000 {
                while !w.push(i as f32) {
                    std::thread::yield_now();
                }
            }
        });
        for i in 0..200_000 {
            let v = loop {
                match r.pop() {
                    Some(v) => break v,
                    None => std::thread::yield_now(),
                }
            };
            assert_eq!(v, i as f32);
        }
        t.join().unwrap();
        assert!(r.is_empty());
    }
}
