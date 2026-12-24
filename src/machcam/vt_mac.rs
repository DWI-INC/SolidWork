//! H.264 and H.265 with VideoToolbox: the hardware decoder of the Mac.

use super::decode::{is_key, is_param, is_slice, Codec, Unit, Video};
use super::{Fault, Picture};
use block2::RcBlock;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    kCMBlockBufferAssureMemoryNowFlag, CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionCreateFromH264ParameterSets, CMVideoFormatDescriptionCreateFromHEVCParameterSets,
};
use objc2_core_video::{
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA, CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_video_toolbox::{VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession};
use std::ptr::{null, null_mut, NonNull};
use std::sync::{Arc, Mutex};

pub struct Decoder {
    codec: Codec,
    /// VPS (H.265), SPS, PPS as last seen
    params: Vec<Vec<u8>>,
    run: Option<(CFRetained<VTDecompressionSession>, CFRetained<CMFormatDescription>)>,
    /// a picture that stands on its own has been decoded
    begun: bool,
    fails: u32,
}

// SAFETY: a decompression session and a format description may be used from any thread, one at a
// time; the decoder is owned by its worker thread.
unsafe impl Send for Decoder {}

/// The order in which parameter sets are handed over: VPS, SPS, PPS.
fn rank(codec: Codec, n: &[u8]) -> u8 {
    match codec {
        Codec::H264 => n[0] & 31,
        Codec::H265 => (n[0] >> 1) & 63,
    }
}

impl Decoder {
    pub fn new(codec: Codec) -> Self {
        Decoder { codec, params: vec![], run: None, begun: false, fails: 0 }
    }

    fn close(&mut self) {
        if let Some((s, _)) = self.run.take() {
            // SAFETY: a valid session, not used afterwards
            unsafe { s.invalidate() };
        }
        self.begun = false;
    }

    /// Takes over a parameter set; a changed one needs a new session.
    fn learn(&mut self, n: &[u8]) {
        let k = rank(self.codec, n);
        match self.params.iter_mut().find(|p| rank(self.codec, p) == k) {
            Some(p) if p == n => return,
            Some(p) => *p = n.to_vec(),
            None => {
                self.params.push(n.to_vec());
                let codec = self.codec;
                self.params.sort_by_key(|p| rank(codec, p));
            }
        }
        self.close();
    }

    fn open(&mut self) -> Result<bool, Fault> {
        if self.run.is_some() {
            return Ok(true);
        }
        if self.params.len() < if self.codec == Codec::H264 { 2 } else { 3 } {
            return Ok(false);
        }
        let mut ptrs: Vec<NonNull<u8>> = self.params.iter().filter_map(|p| NonNull::new(p.as_ptr().cast_mut())).collect();
        let mut sizes: Vec<usize> = self.params.iter().map(Vec::len).collect();
        let mut fmt: *const CMFormatDescription = null();
        let bad = |s: i32| Fault::Codec(format!("Dieses {}-Video kann der Mac nicht abspielen (VideoToolbox {s}). In der Kamera ein einfacheres Profil (Main) oder MJPEG einstellen.", self.codec.name()));
        // SAFETY: the pointers and sizes describe the living vectors in `params`; `fmt` receives a
        // description that we own
        let st = unsafe {
            let (p, s, out) = (NonNull::new_unchecked(ptrs.as_mut_ptr()), NonNull::new_unchecked(sizes.as_mut_ptr()), NonNull::from(&mut fmt));
            match self.codec {
                Codec::H264 => CMVideoFormatDescriptionCreateFromH264ParameterSets(None, ptrs.len(), p, s, 4, out),
                Codec::H265 => CMVideoFormatDescriptionCreateFromHEVCParameterSets(None, ptrs.len(), p, s, 4, None, out),
            }
        };
        let Some(fmt) = NonNull::new(fmt.cast_mut()).filter(|_| st == 0) else { return Err(bad(st)) };
        // SAFETY: created above with a retain count of one
        let fmt = unsafe { CFRetained::from_raw(fmt) };
        // SAFETY: a constant of the framework
        let key: &CFString = unsafe { kCVPixelBufferPixelFormatTypeKey };
        let val = CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32);
        let attrs = CFDictionary::<CFString, CFType>::from_slices(&[key], &[val.as_ref()]);
        let mut s: *mut VTDecompressionSession = null_mut();
        // SAFETY: valid objects; no callback, the pictures come to the handler of each call
        let st = unsafe { VTDecompressionSession::create(None, &fmt, None, Some(attrs.as_opaque()), null(), NonNull::from(&mut s)) };
        let Some(s) = NonNull::new(s).filter(|_| st == 0) else { return Err(bad(st)) };
        // SAFETY: created above with a retain count of one
        self.run = Some((unsafe { CFRetained::from_raw(s) }, fmt));
        Ok(true)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.close();
    }
}

/// Copies a BGRA buffer as RGBA.
pub fn picture(b: &CVPixelBuffer) -> Option<Picture> {
    if CVPixelBufferGetPixelFormatType(b) != kCVPixelFormatType_32BGRA {
        return None;
    }
    // SAFETY: a valid buffer, unlocked below with the same flag
    if unsafe { CVPixelBufferLockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let (w, h, row) = (CVPixelBufferGetWidth(b), CVPixelBufferGetHeight(b), CVPixelBufferGetBytesPerRow(b));
    let base = CVPixelBufferGetBaseAddress(b) as *const u8;
    let mut rgba = vec![];
    if !base.is_null() && row >= w * 4 {
        rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            // SAFETY: the locked buffer has `h` rows of `row` bytes, of which `w` * 4 are picture
            let src = unsafe { std::slice::from_raw_parts(base.add(y * row), w * 4) };
            for (d, s) in rgba[y * w * 4..].as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                *d = [s[2], s[1], s[0], 255];
            }
        }
    }
    // SAFETY: locked above
    unsafe { CVPixelBufferUnlockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly) };
    (!rgba.is_empty()).then_some(Picture { w, h, rgba })
}

impl Video for Decoder {
    fn decode(&mut self, unit: &Unit, want: bool) -> Result<Option<Picture>, Fault> {
        let codec = self.codec;
        for n in unit.iter().filter(|n| is_param(codec, n)) {
            self.learn(n);
        }
        let key = unit.iter().any(|n| is_key(self.codec, n));
        // decoding begins with a picture that stands on its own; before it there is only grey
        if !(self.begun || key) || !self.open()? {
            return Ok(None);
        }
        let mut data = vec![];
        for n in unit.iter().filter(|n| is_slice(self.codec, n)) {
            data.extend_from_slice(&(n.len() as u32).to_be_bytes());
            data.extend_from_slice(n);
        }
        // clones only count up: `self` is free for `close` below
        let Some((session, fmt)) = self.run.clone().filter(|_| !data.is_empty()) else { return Ok(None) };
        let got: Arc<Mutex<(i32, Option<Picture>)>> = Arc::default();
        let g = got.clone();
        let take = RcBlock::new(move |st: i32, _: VTDecodeInfoFlags, img: *mut CVImageBuffer, _: CMTime, _: CMTime| {
            // SAFETY: null or a picture that lives during this call
            let p = unsafe { img.as_ref() }.filter(|_| want && st == 0).and_then(picture);
            if let Ok(mut g) = g.lock() {
                *g = (st, p);
            }
        });
        let size = data.len();
        // SAFETY: block and sample buffers are created with a retain count of one and released by
        // CFRetained; the block buffer has its own memory, filled from `data`. The session decodes
        // before the calls return, so `take` outlives its use.
        let st = unsafe {
            let mut b: *mut CMBlockBuffer = null_mut();
            let st = CMBlockBuffer::create_with_memory_block(None, null_mut(), size, None, null(), 0, size, kCMBlockBufferAssureMemoryNowFlag, NonNull::from(&mut b));
            let Some(b) = NonNull::new(b).filter(|_| st == 0) else { return Err(Fault::Lost(format!("Kein Speicher für das Video ({st})."))) };
            let b = CFRetained::from_raw(b);
            CMBlockBuffer::replace_data_bytes(NonNull::new_unchecked(data.as_mut_ptr().cast()), &b, 0, size);
            let mut s: *mut CMSampleBuffer = null_mut();
            let st = CMSampleBuffer::create_ready(None, Some(&b), Some(&fmt), 1, 0, null(), 1, &size, NonNull::from(&mut s));
            let Some(s) = NonNull::new(s).filter(|_| st == 0) else { return Err(Fault::Lost(format!("Video nicht lesbar ({st})."))) };
            let s = CFRetained::from_raw(s);
            let st = session.decode_frame_with_output_handler(&s, VTDecodeFrameFlags(0), null_mut(), RcBlock::as_ptr(&take));
            session.wait_for_asynchronous_frames();
            st
        };
        let (inner, pic) = got.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
        let st = if st != 0 { st } else { inner };
        if st != 0 {
            // a damaged picture, or the session went away with a sleep of the Mac: start again
            self.close();
            self.fails += 1;
            if self.fails > 20 {
                return Err(Fault::Codec(format!("Das {}-Video der Kamera lässt sich nicht abspielen (VideoToolbox {st}).", self.codec.name())));
            }
            return Ok(None);
        }
        self.begun = true;
        self.fails = 0;
        Ok(pic)
    }
    fn name(&self) -> &'static str {
        "VideoToolbox"
    }
}
