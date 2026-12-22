#![forbid(unsafe_code)]

//! Native Rust + Rune webcam previewer Gary App with live preview, AVFoundation Video Effects
//! and Center Stage, resolution presets, Tinted Glass dropdowns, framing guides, digital
//! zoom/rotation/flip, Copy/Save Photo, persistence, and immediate capture teardown on hide.

pub mod image_ops;
pub mod overlay;
pub mod prefs;
pub mod state;
pub mod view;

pub use image_ops::{
    CameraAdjustments, CameraOverlayGuide, CameraRotation, MAX_ZOOM_PCT, MIN_ZOOM_PCT,
    mirror_rgba_horizontal, process_frame,
};
pub use overlay::{CameraOverlayState, attach_camera_overlay};
pub use prefs::CameraPrefs;
pub use state::{
    CameraDropdown, CameraEffect, CameraEvent, CameraFeedback, CameraMachine, CameraPhase,
    CameraStatus,
};
pub use view::{
    CAMERA_SHADOW_PAD, CAMERA_VIEWPORT_H, CAMERA_VIEWPORT_W, CAMERA_WIDTH, CameraActionFn,
    CameraUiAction, render_camera, render_camera_padded,
};
