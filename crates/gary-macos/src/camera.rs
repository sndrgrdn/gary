#![allow(unsafe_code)]

//! Native macOS `AVFoundation` camera discovery, access prompt, and throttled RGBA8 capture.

use std::ffi::{CStr, c_void};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use gary_types::{
    CameraDevice, CameraFrame, CameraPosition, CameraResolution, CameraSystemEffects,
    PermissionState,
};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFNumber, CFRetained};
use objc2_foundation::{NSArray, NSString};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeVideo: *const NSString;
    static AVCaptureSessionPreset3840x2160: *const NSString;
    static AVCaptureSessionPreset1920x1080: *const NSString;
    static AVCaptureSessionPreset1280x720: *const NSString;
    static AVCaptureSessionPresetMedium: *const NSString;
    static AVCaptureDeviceTypeBuiltInWideAngleCamera: *const NSString;
    static AVCaptureDeviceTypeExternal: *const NSString;
    static AVCaptureDeviceTypeContinuityCamera: *const NSString;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetImageBuffer(sbuf: *const c_void) -> *mut c_void;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: *const c_void;
    fn CVPixelBufferLockBaseAddress(pixel_buffer: *mut c_void, lock_flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pixel_buffer: *mut c_void, lock_flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(pixel_buffer: *mut c_void) -> *mut u8;
    fn CVPixelBufferGetWidth(pixel_buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(pixel_buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetBytesPerRow(pixel_buffer: *mut c_void) -> usize;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const std::ffi::c_char, attr: *mut c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

const K_CV_PIXEL_FORMAT_TYPE_32_BGRA: i32 = 0x4247_5241;
const K_CV_PIXEL_BUFFER_LOCK_READ_ONLY: u64 = 1;
const CENTER_STAGE_CONTROL_MODE_COOPERATIVE: isize = 2;
const SYSTEM_UI_VIDEO_EFFECTS: isize = 1;
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(38);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const QUEUE_LABEL: &CStr = c"com.sndrgrdn.gary.camera";

const fn max_preview_width(resolution: CameraResolution) -> usize {
    match resolution {
        CameraResolution::Hd720 => 960,
        CameraResolution::Hd1080 => 1280,
        CameraResolution::Uhd4k => 1920,
    }
}

fn video_media_type() -> Option<&'static NSString> {
    // SAFETY: Linked AVFoundation constant `AVMediaTypeVideo` is immortal and non-null.
    unsafe { AVMediaTypeVideo.as_ref() }
}

fn authorization_state() -> PermissionState {
    let (Some(cls), Some(media_type)) = (AnyClass::get(c"AVCaptureDevice"), video_media_type())
    else {
        return PermissionState::Unavailable;
    };
    // SAFETY: Standard `AVCaptureDevice` authorization status query (`AVAuthorizationStatus`).
    let status: isize = unsafe { msg_send![cls, authorizationStatusForMediaType: media_type] };
    match status {
        3 => PermissionState::Granted,
        1 | 2 => PermissionState::Denied,
        _ => PermissionState::NotDetermined,
    }
}

/// Prompts the user for camera access and waits up to [`REQUEST_TIMEOUT`].
pub fn request_camera_access() -> PermissionState {
    let cur = authorization_state();
    if cur == PermissionState::Granted || cur == PermissionState::Unavailable {
        return cur;
    }
    let (Some(cls), Some(media_type)) = (AnyClass::get(c"AVCaptureDevice"), video_media_type())
    else {
        return PermissionState::Unavailable;
    };
    let done = Arc::new((Mutex::new(None::<bool>), Condvar::new()));
    let done_cb = Arc::clone(&done);
    let block = RcBlock::new(move |granted: Bool| {
        let guard = done_cb.0.lock();
        if let Ok(mut slot) = guard {
            *slot = Some(granted.as_bool());
            done_cb.1.notify_all();
        }
    });
    // SAFETY: Valid `AVCaptureDevice` class, media type constant, and `RcBlock`.
    unsafe {
        let _: () = msg_send![
            cls,
            requestAccessForMediaType: media_type,
            completionHandler: &*block
        ];
    }
    let guard = done.0.lock();
    if let Ok(slot) = guard {
        drop(
            done.1
                .wait_timeout_while(slot, REQUEST_TIMEOUT, |v| v.is_none()),
        );
    }
    authorization_state()
}

fn device_types_array() -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"NSMutableArray")?;
    // SAFETY: Standard `NSMutableArray` filled with linked `AVCaptureDeviceType*` constants.
    unsafe {
        let arr: Option<Retained<AnyObject>> = msg_send![cls, new];
        let arr = arr?;
        for ptr in [
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
            AVCaptureDeviceTypeContinuityCamera,
        ] {
            if !ptr.is_null() {
                let _: () = msg_send![&*arr, addObject: ptr];
            }
        }
        Some(arr)
    }
}

fn discovery_devices() -> Vec<Retained<AnyObject>> {
    let (Some(session_cls), Some(media_type), Some(types)) = (
        AnyClass::get(c"AVCaptureDeviceDiscoverySession"),
        video_media_type(),
        device_types_array(),
    ) else {
        return Vec::new();
    };
    // SAFETY: Standard AVFoundation discovery session query.
    unsafe {
        let session: Option<Retained<AnyObject>> = msg_send![
            session_cls,
            discoverySessionWithDeviceTypes: &*types,
            mediaType: media_type,
            position: 0_isize
        ];
        let Some(session) = session else {
            return Vec::new();
        };
        let arr_ptr: *const AnyObject = msg_send![&*session, devices];
        if arr_ptr.is_null() {
            return Vec::new();
        }
        let arr: &NSArray<AnyObject> = &*arr_ptr.cast::<NSArray<AnyObject>>();
        (0..arr.len()).map(|i| arr.objectAtIndex(i)).collect()
    }
}

fn nsstring_opt(ptr: *const AnyObject) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes a borrowed `NSString*` (or null checked above).
    Some(unsafe { (&*ptr.cast::<NSString>()).to_string() })
}

fn device_supports_center_stage(dev: &AnyObject) -> bool {
    // SAFETY: Guards `formats` and `isCenterStageSupported` with `respondsToSelector:`.
    unsafe {
        let has_formats: bool = msg_send![dev, respondsToSelector: objc2::sel!(formats)];
        if !has_formats {
            return false;
        }
        let arr_ptr: *const AnyObject = msg_send![dev, formats];
        if arr_ptr.is_null() {
            return false;
        }
        let arr: &NSArray<AnyObject> = &*arr_ptr.cast::<NSArray<AnyObject>>();
        for i in 0..arr.len() {
            let fmt = arr.objectAtIndex(i);
            let ok: bool =
                msg_send![&*fmt, respondsToSelector: objc2::sel!(isCenterStageSupported)];
            if ok {
                let supported: bool = msg_send![&*fmt, isCenterStageSupported];
                if supported {
                    return true;
                }
            }
        }
        false
    }
}

/// Reads system-wide AVFoundation video effects flags for `device_id` (or default camera).
#[must_use]
pub fn camera_system_effects(device_id: Option<&str>) -> CameraSystemEffects {
    autoreleasepool(|_| {
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return CameraSystemEffects::default();
        };
        let center_stage_supported =
            select_capture_device(device_id).is_some_and(|d| device_supports_center_stage(&d));
        // SAFETY: Queries AVFoundation class boolean getters with their real `bool` ABI only when selectors exist.
        unsafe {
            macro_rules! query_class_bool {
                ($sel:ident) => {{
                    let ok: bool = msg_send![cls, respondsToSelector: objc2::sel!($sel)];
                    if ok {
                        let val: bool = msg_send![cls, $sel];
                        val
                    } else {
                        false
                    }
                }};
            }
            CameraSystemEffects {
                center_stage_supported,
                center_stage_enabled: query_class_bool!(isCenterStageEnabled),
                portrait_enabled: query_class_bool!(isPortraitEffectEnabled),
                studio_light_enabled: query_class_bool!(isStudioLightEnabled),
            }
        }
    })
}

/// Toggles system-wide Center Stage in cooperative mode when supported.
#[must_use]
pub fn set_camera_center_stage(enabled: bool) -> bool {
    autoreleasepool(|_| {
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return false;
        };
        // SAFETY: Guards class setters with `respondsToSelector:` before invoking.
        unsafe {
            let has_mode: bool =
                msg_send![cls, respondsToSelector: objc2::sel!(setCenterStageControlMode:)];
            let has_enabled: bool =
                msg_send![cls, respondsToSelector: objc2::sel!(setCenterStageEnabled:)];
            if !has_mode || !has_enabled {
                return false;
            }
            let _: () =
                msg_send![cls, setCenterStageControlMode: CENTER_STAGE_CONTROL_MODE_COOPERATIVE];
            let _: () = msg_send![cls, setCenterStageEnabled: enabled];
            true
        }
    })
}

/// Opens the native macOS Video Effects popover (Portrait, Studio Light, Center Stage, Reactions).
#[must_use]
pub fn show_camera_video_effects() -> bool {
    autoreleasepool(|_| {
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return false;
        };
        // SAFETY: Guards `+showSystemUserInterface:` with `respondsToSelector:` before invoking.
        unsafe {
            let ok: bool =
                msg_send![cls, respondsToSelector: objc2::sel!(showSystemUserInterface:)];
            if !ok {
                return false;
            }
            let _: () = msg_send![cls, showSystemUserInterface: SYSTEM_UI_VIDEO_EFFECTS];
            true
        }
    })
}

/// Enumerates video capture devices visible to AVFoundation.
#[must_use]
pub fn camera_devices() -> Vec<CameraDevice> {
    autoreleasepool(|_| {
        let default_id: Option<String> = AnyClass::get(c"AVCaptureDevice")
            .zip(video_media_type())
            .and_then(|(cls, media_type)| {
                // SAFETY: Returns default video capture device or nil.
                unsafe {
                    let dev: *const AnyObject =
                        msg_send![cls, defaultDeviceWithMediaType: media_type];
                    if dev.is_null() {
                        return None;
                    }
                    let uid: *const AnyObject = msg_send![dev, uniqueID];
                    nsstring_opt(uid)
                }
            });
        discovery_devices()
            .into_iter()
            .filter_map(|dev| {
                // SAFETY: Valid `AVCaptureDevice` metadata accessors.
                unsafe {
                    let uid_ptr: *const AnyObject = msg_send![&*dev, uniqueID];
                    let name_ptr: *const AnyObject = msg_send![&*dev, localizedName];
                    let id = nsstring_opt(uid_ptr)?;
                    let name = nsstring_opt(name_ptr).unwrap_or_else(|| "Camera".to_owned());
                    let pos: isize = msg_send![&*dev, position];
                    let position = match pos {
                        2 => CameraPosition::Front,
                        1 => CameraPosition::Back,
                        _ => CameraPosition::External,
                    };
                    let is_default = default_id.as_deref() == Some(id.as_str());
                    let center_stage_supported = device_supports_center_stage(&dev);
                    Some(CameraDevice {
                        id,
                        name,
                        is_default,
                        position,
                        center_stage_supported,
                    })
                }
            })
            .collect()
    })
}

struct DelegateIvars {
    on_frame: Arc<dyn Fn(CameraFrame) + Send + Sync>,
    max_width: usize,
    last_emit: Mutex<Option<Instant>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "GaryCameraSampleDelegate"]
    #[ivars = DelegateIvars]
    struct CameraSampleDelegate;

    impl CameraSampleDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output_sample_buffer(
            &self,
            _output: &AnyObject,
            sample_buffer: *mut c_void,
            _connection: &AnyObject,
        ) {
            #[expect(
                clippy::disallowed_methods,
                reason = "AVCapture delegate throttles real OS camera callbacks to ~24 fps"
            )]
            let now = Instant::now();
            {
                let Ok(mut last) = self.ivars().last_emit.lock() else {
                    return;
                };
                if let Some(prev) = *last
                    && now.duration_since(prev) < MIN_FRAME_INTERVAL
                {
                    return;
                }
                *last = Some(now);
            }
            if sample_buffer.is_null() {
                return;
            }
            if let Some(frame) = extract_bgra_frame(sample_buffer, self.ivars().max_width) {
                (self.ivars().on_frame)(frame);
            }
        }
    }
);

fn extract_bgra_frame(sample_buffer: *mut c_void, max_width: usize) -> Option<CameraFrame> {
    // SAFETY: `sample_buffer` is a valid `CMSampleBufferRef` scoped to this delegate callback.
    let pixel_buf = unsafe { CMSampleBufferGetImageBuffer(sample_buffer) };
    if pixel_buf.is_null() {
        return None;
    }
    // SAFETY: Locks `CVPixelBuffer` read-only and always pairs with unlock before returning.
    unsafe {
        if CVPixelBufferLockBaseAddress(pixel_buf, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY) != 0 {
            return None;
        }
        let result = (|| {
            let src_w = CVPixelBufferGetWidth(pixel_buf);
            let src_h = CVPixelBufferGetHeight(pixel_buf);
            let bpr = CVPixelBufferGetBytesPerRow(pixel_buf);
            let base = CVPixelBufferGetBaseAddress(pixel_buf);
            if base.is_null() || src_w == 0 || src_h == 0 || bpr < src_w.saturating_mul(4) {
                return None;
            }
            let (dst_w, dst_h) = if src_w > max_width {
                let h = ((src_h as u64).saturating_mul(max_width as u64) / src_w as u64).max(1)
                    as usize;
                (max_width, h)
            } else {
                (src_w, src_h)
            };
            let mut rgba = vec![0u8; dst_w.saturating_mul(dst_h).saturating_mul(4)];
            let dst_bpr = dst_w.saturating_mul(4);
            for (y, dst_row) in rgba.chunks_exact_mut(dst_bpr).enumerate() {
                let sy = (y.saturating_mul(src_h)) / dst_h;
                let row_ptr = base.wrapping_byte_add(sy.saturating_mul(bpr));
                let (dst_pixels, _) = dst_row.as_chunks_mut::<4>();
                for (x, dst_px) in dst_pixels.iter_mut().enumerate() {
                    let sx = (x.saturating_mul(src_w)) / dst_w;
                    let src_px = row_ptr.wrapping_byte_add(sx.saturating_mul(4));
                    dst_px[0] = *src_px.wrapping_byte_add(2);
                    dst_px[1] = *src_px.wrapping_byte_add(1);
                    dst_px[2] = *src_px;
                    dst_px[3] = 255;
                }
            }
            Some(CameraFrame {
                width: dst_w as u32,
                height: dst_h as u32,
                rgba: Arc::from(rgba),
            })
        })();
        let _ = CVPixelBufferUnlockBaseAddress(pixel_buf, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY);
        result
    }
}

/// Active AVFoundation capture session guard; dropping stops the session and turns off the LED.
pub struct MacosCameraHandle {
    session: Retained<AnyObject>,
    output: Retained<AnyObject>,
    _delegate: Retained<CameraSampleDelegate>,
    queue: *mut c_void,
}

// SAFETY: `AVCaptureSession stopRunning` and `dispatch_release` are thread-safe on macOS, and
// `MacosCameraHandle` owns its retained Objective-C references exclusively.
unsafe impl Send for MacosCameraHandle {}

impl Drop for MacosCameraHandle {
    fn drop(&mut self) {
        // SAFETY: Clears delegate and halts `AVCaptureSession` before releasing queue.
        unsafe {
            let _: () = msg_send![
                &*self.output,
                setSampleBufferDelegate: std::ptr::null::<AnyObject>(),
                queue: std::ptr::null_mut::<c_void>()
            ];
            let _: () = msg_send![&*self.session, stopRunning];
            if !self.queue.is_null() {
                dispatch_release(self.queue);
                self.queue = std::ptr::null_mut();
            }
        }
    }
}

fn select_capture_device(device_id: Option<&str>) -> Option<Retained<AnyObject>> {
    if let Some(wanted) = device_id {
        for dev in discovery_devices() {
            // SAFETY: Valid `AVCaptureDevice` uniqueID read.
            let matches = unsafe {
                let uid: *const AnyObject = msg_send![&*dev, uniqueID];
                nsstring_opt(uid).as_deref() == Some(wanted)
            };
            if matches {
                return Some(dev);
            }
        }
    }
    let (cls, media_type) = (AnyClass::get(c"AVCaptureDevice")?, video_media_type()?);
    // SAFETY: Returns default video capture device or nil.
    unsafe { msg_send![cls, defaultDeviceWithMediaType: media_type] }
}

/// Starts live camera frame capture for `device_id` at `resolution`.
pub fn start_camera_capture(
    device_id: Option<&str>,
    resolution: CameraResolution,
    on_frame: Arc<dyn Fn(CameraFrame) + Send + Sync>,
) -> Result<MacosCameraHandle, String> {
    if authorization_state() != PermissionState::Granted {
        return Err("Camera permission not granted".to_owned());
    }
    autoreleasepool(|_| {
        let device = select_capture_device(device_id)
            .ok_or_else(|| "No camera device available".to_owned())?;
        let session_cls = AnyClass::get(c"AVCaptureSession")
            .ok_or_else(|| "AVCaptureSession unavailable".to_owned())?;
        let input_cls = AnyClass::get(c"AVCaptureDeviceInput")
            .ok_or_else(|| "AVCaptureDeviceInput unavailable".to_owned())?;
        let output_cls = AnyClass::get(c"AVCaptureVideoDataOutput")
            .ok_or_else(|| "AVCaptureVideoDataOutput unavailable".to_owned())?;
        let dict_cls = AnyClass::get(c"NSMutableDictionary")
            .ok_or_else(|| "NSMutableDictionary unavailable".to_owned())?;

        // SAFETY: Standard AVFoundation capture session setup with nil-checked returns.
        unsafe {
            let session: Option<Retained<AnyObject>> = msg_send![session_cls, new];
            let session = session.ok_or_else(|| "Failed to create capture session".to_owned())?;
            let candidates: &[*const NSString] = match resolution {
                CameraResolution::Uhd4k => &[
                    AVCaptureSessionPreset3840x2160,
                    AVCaptureSessionPreset1920x1080,
                    AVCaptureSessionPreset1280x720,
                    AVCaptureSessionPresetMedium,
                ],
                CameraResolution::Hd1080 => &[
                    AVCaptureSessionPreset1920x1080,
                    AVCaptureSessionPreset1280x720,
                    AVCaptureSessionPresetMedium,
                ],
                CameraResolution::Hd720 => {
                    &[AVCaptureSessionPreset1280x720, AVCaptureSessionPresetMedium]
                }
            };
            for &preset in candidates {
                if !preset.is_null() {
                    let ok: bool = msg_send![&*session, canSetSessionPreset: preset];
                    if ok {
                        let _: () = msg_send![&*session, setSessionPreset: preset];
                        break;
                    }
                }
            }
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let input: Option<Retained<AnyObject>> = msg_send![
                input_cls,
                deviceInputWithDevice: &*device,
                error: &raw mut err
            ];
            let input = input.ok_or_else(|| "Failed to open camera input".to_owned())?;
            let can_add_in: bool = msg_send![&*session, canAddInput: &*input];
            if !can_add_in {
                return Err("Cannot add camera input to session".to_owned());
            }
            let _: () = msg_send![&*session, addInput: &*input];

            let output: Option<Retained<AnyObject>> = msg_send![output_cls, new];
            let output = output.ok_or_else(|| "Failed to create video output".to_owned())?;
            let _: () = msg_send![&*output, setAlwaysDiscardsLateVideoFrames: true];
            let settings: Option<Retained<AnyObject>> = msg_send![dict_cls, new];
            if let Some(settings) = settings
                && !kCVPixelBufferPixelFormatTypeKey.is_null()
            {
                let fmt = CFNumber::new_i32(K_CV_PIXEL_FORMAT_TYPE_32_BGRA);
                let _: () = msg_send![
                    &*settings,
                    setObject: CFRetained::as_ptr(&fmt).as_ptr().cast::<c_void>(),
                    forKey: kCVPixelBufferPixelFormatTypeKey
                ];
                let _: () = msg_send![&*output, setVideoSettings: &*settings];
            }
            let can_add_out: bool = msg_send![&*session, canAddOutput: &*output];
            if !can_add_out {
                return Err("Cannot add video output to session".to_owned());
            }
            let _: () = msg_send![&*session, addOutput: &*output];

            let delegate = CameraSampleDelegate::alloc().set_ivars(DelegateIvars {
                on_frame,
                max_width: max_preview_width(resolution),
                last_emit: Mutex::new(None),
            });
            let delegate: Retained<CameraSampleDelegate> = msg_send![super(delegate), init];
            let queue = dispatch_queue_create(QUEUE_LABEL.as_ptr(), std::ptr::null_mut());
            if queue.is_null() {
                return Err("Failed to create camera dispatch queue".to_owned());
            }
            let _: () = msg_send![
                &*output,
                setSampleBufferDelegate: Retained::as_ptr(&delegate),
                queue: queue
            ];
            let _: () = msg_send![&*session, startRunning];
            Ok(MacosCameraHandle {
                session,
                output,
                _delegate: delegate,
                queue,
            })
        }
    })
}
