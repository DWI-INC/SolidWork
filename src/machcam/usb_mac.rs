//! USB cameras through AVFoundation.

use super::net::Cancel;
use super::usb::{Device, Mode};
use super::vt_mac::picture;
use super::{Fault, Picture};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA};
use objc2_foundation::{NSBundle, NSDictionary, NSNumber, NSString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Size and highest rate of a format.
fn mode(f: &AVCaptureDeviceFormat) -> Mode {
    // SAFETY: plain getters of a valid format
    unsafe {
        let d = CMVideoFormatDescriptionGetDimensions(&f.formatDescription());
        let fps = f.videoSupportedFrameRateRanges().iter().map(|r| r.maxFrameRate()).fold(0.0, f64::max);
        Mode { w: d.width.max(0) as u32, h: d.height.max(0) as u32, fps: fps.round() as u32 }
    }
}

#[allow(deprecated)]
pub fn list() -> Result<Vec<Device>, Fault> {
    // SAFETY: getters; the list may be read without the camera permission
    unsafe {
        let Some(video) = AVMediaTypeVideo else { return Ok(vec![]) };
        Ok(AVCaptureDevice::devicesWithMediaType(video)
            .iter()
            .map(|d| {
                let mut modes: Vec<Mode> = d.formats().iter().map(|f| mode(&f)).collect();
                modes.sort_by(|a, b| b.cmp(a));
                modes.dedup_by(|a, b| (a.w, a.h) == (b.w, b.h));
                Device { id: d.uniqueID().to_string(), name: d.localizedName().to_string(), modes }
            })
            .collect())
    }
}

struct Ivars {
    tx: mpsc::SyncSender<Option<Picture>>,
    want: Arc<AtomicBool>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class does not implement Drop
    #[unsafe(super(NSObject))]
    #[name = "SolidWorkCameraReceiver"]
    #[ivars = Ivars]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Receiver {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn output(&self, _: &AVCaptureOutput, b: &CMSampleBuffer, _: &AVCaptureConnection) {
            let v = self.ivars();
            // SAFETY: the buffer is valid during the call
            let p = if v.want.load(Ordering::Relaxed) { unsafe { b.image_buffer() }.and_then(|i| picture(&i)) } else { None };
            // nobody waits for it: the picture is dropped
            let _ = v.tx.try_send(p);
        }
    }
);

impl Receiver {
    fn new(v: Ivars) -> Retained<Self> {
        let this = Self::alloc().set_ivars(v);
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }
}

/// The user's permission; asks for it once.
fn permission(cancel: &Cancel) -> Result<(), Fault> {
    let no = || Fault::Denied("SolidWork darf die Kamera nicht benutzen. Freigeben unter Systemeinstellungen ▸ Datenschutz & Sicherheit ▸ Kamera.".into());
    // SAFETY: a constant and getters; the handler only stores the answer
    unsafe {
        let Some(video) = AVMediaTypeVideo else { return Err(no()) };
        match AVCaptureDevice::authorizationStatusForMediaType(video) {
            AVAuthorizationStatus::Authorized => return Ok(()),
            AVAuthorizationStatus::NotDetermined => {}
            _ => return Err(no()),
        }
        // macOS ends a program that asks without a reason in its Info.plist
        if NSBundle::mainBundle().objectForInfoDictionaryKey(&NSString::from_str("NSCameraUsageDescription")).is_none() {
            return Err(Fault::Denied("USB-Kameras gehen nur in der installierten App SolidWork.app, nicht im direkt gestarteten Programm.".into()));
        }
        let answer: Arc<Mutex<Option<bool>>> = Arc::default();
        let a = answer.clone();
        let done = RcBlock::new(move |ok: Bool| {
            if let Ok(mut a) = a.lock() {
                *a = Some(ok.as_bool());
            }
        });
        AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &done);
        loop {
            match answer.lock().ok().and_then(|a| *a) {
                Some(true) => return Ok(()),
                Some(false) => return Err(no()),
                None if cancel.wait(Duration::from_millis(100)) => return Err(Fault::Cancelled),
                None => {}
            }
        }
    }
}

pub struct Capture {
    session: Retained<AVCaptureSession>,
    out: Retained<AVCaptureVideoDataOutput>,
    _receiver: Retained<Receiver>,
    _queue: DispatchRetained<DispatchQueue>,
    rx: mpsc::Receiver<Option<Picture>>,
    want: Arc<AtomicBool>,
    device: Retained<AVCaptureDevice>,
}

// SAFETY: AVCaptureSession may be driven from any one thread; the capture is owned by its worker
unsafe impl Send for Capture {}

pub fn open(id: &str, w: u32, h: u32, fps: u32, cancel: &Cancel) -> Result<Capture, Fault> {
    permission(cancel)?;
    let busy = || Fault::Lost("Die USB-Kamera lässt sich nicht öffnen. Vielleicht benutzt sie gerade ein anderes Programm.".into());
    // SAFETY: calls in the order AVFoundation asks for, all from this thread
    unsafe {
        let device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)).ok_or_else(|| Fault::Unreachable("Die USB-Kamera ist nicht angeschlossen.".into()))?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(|_| busy())?;
        let session = AVCaptureSession::new();
        let out = AVCaptureVideoDataOutput::new();
        let key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
        let val = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let val: &AnyObject = &val;
        out.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[val])));
        out.setAlwaysDiscardsLateVideoFrames(true);
        let (tx, rx) = mpsc::sync_channel(1);
        let want = Arc::new(AtomicBool::new(true));
        let receiver = Receiver::new(Ivars { tx, want: want.clone() });
        let queue = DispatchQueue::new("io.github.dwi-inc.solidwork.camera", None);
        out.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*receiver)), Some(&queue));
        session.beginConfiguration();
        if !session.canAddInput(&input) || !session.canAddOutput(&out) {
            return Err(busy());
        }
        session.addInput(&input);
        session.addOutput(&out);
        session.commitConfiguration();
        // after adding the input: the session would set its own format again
        if w > 0 && h > 0 {
            let fits = device.formats().iter().find(|f| {
                let m = mode(f);
                (m.w, m.h) == (w, h) && m.fps >= fps
            });
            if let (Some(f), Ok(())) = (fits, device.lockForConfiguration()) {
                let top = mode(&f).fps;
                device.setActiveFormat(&f);
                if fps > 0 && fps < top && f.videoSupportedFrameRateRanges().iter().any(|r| r.minFrameRate() <= fps as f64 && fps as f64 <= r.maxFrameRate()) {
                    device.setActiveVideoMinFrameDuration(CMTime::new(1, fps as i32));
                }
                device.unlockForConfiguration();
            }
        }
        session.startRunning();
        Ok(Capture { session, out, _receiver: receiver, _queue: queue, rx, want, device })
    }
}

impl Capture {
    pub fn next(&mut self, want: bool, cancel: &Cancel) -> Result<Option<Picture>, Fault> {
        self.want.store(want, Ordering::Relaxed);
        let t = Instant::now();
        loop {
            cancel.check()?;
            match self.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(p) => return Ok(p),
                Err(_) => {
                    // SAFETY: a getter
                    if !unsafe { self.device.isConnected() } {
                        return Err(Fault::Lost("Die USB-Kamera wurde abgezogen.".into()));
                    }
                    if t.elapsed() > Duration::from_secs(12) {
                        return Err(Fault::Timeout("Die USB-Kamera liefert seit 12 Sekunden kein Bild.".into()));
                    }
                }
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: ends what `open` began, on the thread that owns it
        unsafe {
            self.out.setSampleBufferDelegate_queue(None, None);
            self.session.stopRunning();
        }
    }
}
