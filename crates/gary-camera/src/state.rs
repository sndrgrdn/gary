//! Explicit state machine driving the Camera Gary App lifecycle, devices, settings, and effects.

use gary_types::{
    CameraDevice, CameraResolution, CameraSystemEffects, InvariantViolation, PermissionState,
    ensure,
};

use crate::image_ops::{
    CameraAdjustments, CameraOverlayGuide, CameraRotation, MAX_ZOOM_PCT, MIN_ZOOM_PCT,
};

/// Active floating dropdown menu inside the open Camera surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraDropdown {
    Device,
    Guide,
    Rotation,
}

/// Streaming or error status inside an open [`CameraPhase`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraStatus {
    NeedsPermission,
    NoDevices,
    Starting,
    Streaming,
    Error(String),
}

/// Short transient status banner displayed under the camera preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraFeedback {
    CopiedPhoto,
    SavedPhoto(String),
    Error(String),
}

/// Visible phase of [`CameraMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraPhase {
    Hidden,
    Open {
        permission: PermissionState,
        devices: Vec<CameraDevice>,
        selected_device_id: Option<String>,
        adjustments: CameraAdjustments,
        settings_open: bool,
        open_dropdown: Option<CameraDropdown>,
        system_effects: CameraSystemEffects,
        status: CameraStatus,
        feedback: Option<CameraFeedback>,
        frame_seq: u64,
    },
}

/// Inputs handled by [`CameraMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraEvent {
    Toggle,
    Open,
    Dismiss,
    LoadPrefs {
        preferred_device_id: Option<String>,
        adjustments: CameraAdjustments,
    },
    SetContext {
        permission: PermissionState,
        devices: Vec<CameraDevice>,
    },
    SetSystemEffects(CameraSystemEffects),
    FrameReceived,
    CaptureFailed(String),
    ToggleSettings,
    ToggleDropdown(CameraDropdown),
    CloseDropdown,
    ToggleMirror,
    ToggleFlipVertical,
    RotateClockwise,
    SetRotation(CameraRotation),
    CycleGuide,
    SetGuide(CameraOverlayGuide),
    StepZoom(i16),
    ResetAdjustments,
    SetResolution(CameraResolution),
    ToggleCenterStage,
    OpenVideoEffects,
    NextCamera,
    SelectCamera(String),
    CopyPhoto,
    SavePhoto,
    SetFeedback(Option<CameraFeedback>),
    RequestPermission,
    Retry,
}

/// Side effects emitted as data by [`CameraMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraEffect {
    Show,
    Hide,
    StartCapture(Option<String>, CameraResolution),
    StopCapture,
    SetCenterStage(bool),
    ShowVideoEffects,
    SavePrefs,
    CopyPhoto,
    SavePhoto,
    RequestPermission,
}

/// Pure, deterministic state machine for the Camera Gary App.
#[derive(Clone, Debug)]
pub struct CameraMachine {
    phase: CameraPhase,
    adjustments: CameraAdjustments,
    settings_open_pref: bool,
    preferred_device_id: Option<String>,
}

impl Default for CameraMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl CameraMachine {
    /// Creates a new hidden camera machine (defaulting to horizontally mirrored 720p preview).
    #[must_use]
    pub fn new() -> Self {
        Self {
            phase: CameraPhase::Hidden,
            adjustments: CameraAdjustments::default(),
            settings_open_pref: false,
            preferred_device_id: None,
        }
    }

    #[must_use]
    pub const fn phase(&self) -> &CameraPhase {
        &self.phase
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.phase, CameraPhase::Open { .. })
    }

    #[must_use]
    pub const fn adjustments(&self) -> &CameraAdjustments {
        &self.adjustments
    }

    #[must_use]
    pub fn preferred_device_id(&self) -> Option<&str> {
        self.preferred_device_id.as_deref()
    }

    /// Drives one total transition and returns side effects as data.
    pub fn step(&mut self, event: CameraEvent) -> Vec<CameraEffect> {
        match event {
            CameraEvent::Toggle => match self.phase {
                CameraPhase::Hidden => self.open_fresh(PermissionState::NotDetermined, Vec::new()),
                CameraPhase::Open { .. } => self.close_hidden(),
            },
            CameraEvent::Open => match self.phase {
                CameraPhase::Hidden => self.open_fresh(PermissionState::NotDetermined, Vec::new()),
                CameraPhase::Open { .. } => Vec::new(),
            },
            CameraEvent::Dismiss => {
                if let CameraPhase::Open { open_dropdown, .. } = &mut self.phase {
                    if open_dropdown.is_some() {
                        *open_dropdown = None;
                        return Vec::new();
                    }
                    self.close_hidden()
                } else {
                    Vec::new()
                }
            }
            CameraEvent::LoadPrefs {
                preferred_device_id,
                mut adjustments,
            } => {
                adjustments.sanitize();
                self.preferred_device_id = preferred_device_id;
                self.adjustments = adjustments;
                self.sync_adjustments();
                Vec::new()
            }
            CameraEvent::SetContext {
                permission,
                devices,
            } => self.apply_context(permission, devices),
            CameraEvent::SetSystemEffects(effects) => {
                if let CameraPhase::Open { system_effects, .. } = &mut self.phase {
                    *system_effects = effects;
                }
                Vec::new()
            }
            CameraEvent::FrameReceived => {
                if let CameraPhase::Open {
                    permission,
                    status,
                    frame_seq,
                    ..
                } = &mut self.phase
                    && *permission == PermissionState::Granted
                    && matches!(status, CameraStatus::Starting | CameraStatus::Streaming)
                {
                    *status = CameraStatus::Streaming;
                    *frame_seq = frame_seq.saturating_add(1);
                }
                Vec::new()
            }
            CameraEvent::CaptureFailed(msg) => {
                if let CameraPhase::Open {
                    permission, status, ..
                } = &mut self.phase
                    && *permission == PermissionState::Granted
                    && matches!(status, CameraStatus::Starting | CameraStatus::Streaming)
                {
                    *status = CameraStatus::Error(msg);
                }
                Vec::new()
            }
            CameraEvent::ToggleSettings => {
                self.settings_open_pref = !self.settings_open_pref;
                if let CameraPhase::Open {
                    settings_open,
                    open_dropdown,
                    ..
                } = &mut self.phase
                {
                    *settings_open = self.settings_open_pref;
                    if !*settings_open
                        && matches!(
                            *open_dropdown,
                            Some(CameraDropdown::Guide | CameraDropdown::Rotation)
                        )
                    {
                        *open_dropdown = None;
                    }
                }
                Vec::new()
            }
            CameraEvent::ToggleDropdown(dd) => {
                if let CameraPhase::Open { open_dropdown, .. } = &mut self.phase {
                    *open_dropdown = if *open_dropdown == Some(dd) {
                        None
                    } else {
                        Some(dd)
                    };
                }
                Vec::new()
            }
            CameraEvent::CloseDropdown => {
                if let CameraPhase::Open { open_dropdown, .. } = &mut self.phase {
                    *open_dropdown = None;
                }
                Vec::new()
            }
            CameraEvent::ToggleMirror => {
                self.adjustments.mirrored = !self.adjustments.mirrored;
                self.sync_adjustments();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::ToggleFlipVertical => {
                self.adjustments.flip_vertical = !self.adjustments.flip_vertical;
                self.sync_adjustments();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::RotateClockwise => {
                self.adjustments.rotation = self.adjustments.rotation.next_cw();
                self.sync_adjustments();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::SetRotation(rotation) => {
                self.adjustments.rotation = rotation;
                self.sync_adjustments();
                self.clear_dropdown();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::CycleGuide => {
                self.adjustments.guide = self.adjustments.guide.next();
                self.sync_adjustments();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::SetGuide(guide) => {
                self.adjustments.guide = guide;
                self.sync_adjustments();
                self.clear_dropdown();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::StepZoom(delta) => {
                let next = i32::from(self.adjustments.zoom_pct)
                    .saturating_add(i32::from(delta))
                    .clamp(i32::from(MIN_ZOOM_PCT), i32::from(MAX_ZOOM_PCT))
                    as u16;
                self.adjustments.zoom_pct = next;
                self.sync_adjustments();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::ResetAdjustments => {
                self.adjustments.reset_look();
                self.sync_adjustments();
                self.clear_dropdown();
                vec![CameraEffect::SavePrefs]
            }
            CameraEvent::SetResolution(res) => self.set_resolution(res),
            CameraEvent::ToggleCenterStage => self.toggle_center_stage(),
            CameraEvent::OpenVideoEffects => {
                self.clear_dropdown();
                vec![CameraEffect::ShowVideoEffects]
            }
            CameraEvent::NextCamera => self.cycle_camera(),
            CameraEvent::SelectCamera(id) => self.select_camera(id),
            CameraEvent::CopyPhoto => match &self.phase {
                CameraPhase::Open {
                    status: CameraStatus::Streaming,
                    ..
                } => vec![CameraEffect::CopyPhoto],
                _ => Vec::new(),
            },
            CameraEvent::SavePhoto => match &self.phase {
                CameraPhase::Open {
                    status: CameraStatus::Streaming,
                    ..
                } => vec![CameraEffect::SavePhoto],
                _ => Vec::new(),
            },
            CameraEvent::SetFeedback(next) => {
                if let CameraPhase::Open { feedback, .. } = &mut self.phase {
                    *feedback = next;
                }
                Vec::new()
            }
            CameraEvent::RequestPermission => vec![CameraEffect::RequestPermission],
            CameraEvent::Retry => self.retry_capture(),
        }
    }

    fn clear_dropdown(&mut self) {
        if let CameraPhase::Open { open_dropdown, .. } = &mut self.phase {
            *open_dropdown = None;
        }
    }

    fn sync_adjustments(&mut self) {
        if let CameraPhase::Open { adjustments, .. } = &mut self.phase {
            *adjustments = self.adjustments;
        }
    }

    fn set_resolution(&mut self, next: CameraResolution) -> Vec<CameraEffect> {
        if self.adjustments.resolution == next {
            return Vec::new();
        }
        self.adjustments.resolution = next;
        let CameraPhase::Open {
            permission,
            devices,
            selected_device_id,
            adjustments,
            status,
            feedback,
            frame_seq,
            ..
        } = &mut self.phase
        else {
            return vec![CameraEffect::SavePrefs];
        };
        *adjustments = self.adjustments;
        if *permission == PermissionState::Granted && !devices.is_empty() {
            *status = CameraStatus::Starting;
            *feedback = None;
            *frame_seq = 0;
            vec![
                CameraEffect::SavePrefs,
                CameraEffect::StopCapture,
                CameraEffect::StartCapture(selected_device_id.clone(), next),
            ]
        } else {
            vec![CameraEffect::SavePrefs]
        }
    }

    fn toggle_center_stage(&mut self) -> Vec<CameraEffect> {
        let CameraPhase::Open { system_effects, .. } = &mut self.phase else {
            return Vec::new();
        };
        if !system_effects.center_stage_supported {
            return Vec::new();
        }
        let next = !system_effects.center_stage_enabled;
        system_effects.center_stage_enabled = next;
        vec![CameraEffect::SetCenterStage(next)]
    }

    fn open_fresh(
        &mut self,
        permission: PermissionState,
        devices: Vec<CameraDevice>,
    ) -> Vec<CameraEffect> {
        let selected_device_id = choose_device_id(&devices, self.preferred_device_id.as_deref());
        let status = initial_status(permission, &devices);
        let resolution = self.adjustments.resolution;
        self.phase = CameraPhase::Open {
            permission,
            devices,
            selected_device_id: selected_device_id.clone(),
            adjustments: self.adjustments,
            settings_open: self.settings_open_pref,
            open_dropdown: None,
            system_effects: CameraSystemEffects::default(),
            status: status.clone(),
            feedback: None,
            frame_seq: 0,
        };
        let mut effects = vec![CameraEffect::Show];
        if status == CameraStatus::Starting {
            effects.push(CameraEffect::StartCapture(selected_device_id, resolution));
        }
        effects
    }

    fn close_hidden(&mut self) -> Vec<CameraEffect> {
        self.phase = CameraPhase::Hidden;
        vec![CameraEffect::StopCapture, CameraEffect::Hide]
    }

    fn apply_context(
        &mut self,
        next_perm: PermissionState,
        next_devices: Vec<CameraDevice>,
    ) -> Vec<CameraEffect> {
        let resolution = self.adjustments.resolution;
        let CameraPhase::Open {
            permission,
            devices,
            selected_device_id,
            status,
            feedback,
            frame_seq,
            ..
        } = &mut self.phase
        else {
            return Vec::new();
        };
        let prev_status = status.clone();
        let prev_selected = selected_device_id.clone();
        *permission = next_perm;
        let next_selected = choose_device_id(&next_devices, self.preferred_device_id.as_deref());
        *devices = next_devices;
        *selected_device_id = next_selected.clone();
        let desired_status = initial_status(next_perm, devices);

        match desired_status {
            CameraStatus::Starting => {
                let need_restart = prev_status != CameraStatus::Streaming
                    && prev_status != CameraStatus::Starting
                    || prev_selected != next_selected;
                if need_restart {
                    *status = CameraStatus::Starting;
                    *feedback = None;
                    *frame_seq = 0;
                    vec![
                        CameraEffect::StopCapture,
                        CameraEffect::StartCapture(next_selected, resolution),
                    ]
                } else {
                    Vec::new()
                }
            }
            other => {
                *status = other;
                *frame_seq = 0;
                vec![CameraEffect::StopCapture]
            }
        }
    }

    fn cycle_camera(&mut self) -> Vec<CameraEffect> {
        let CameraPhase::Open {
            devices,
            selected_device_id,
            ..
        } = &self.phase
        else {
            return Vec::new();
        };
        if devices.len() < 2 {
            return Vec::new();
        }
        let cur = devices
            .iter()
            .position(|d| Some(d.id.as_str()) == selected_device_id.as_deref())
            .unwrap_or(0);
        let next_idx = (cur + 1) % devices.len();
        let next_id = devices[next_idx].id.clone();
        self.select_camera(next_id)
    }

    fn select_camera(&mut self, device_id: String) -> Vec<CameraEffect> {
        let resolution = self.adjustments.resolution;
        let CameraPhase::Open {
            permission,
            devices,
            selected_device_id,
            open_dropdown,
            status,
            feedback,
            frame_seq,
            ..
        } = &mut self.phase
        else {
            return Vec::new();
        };
        *open_dropdown = None;
        if !devices.iter().any(|d| d.id == device_id) {
            return Vec::new();
        }
        if selected_device_id.as_deref() == Some(device_id.as_str()) {
            return Vec::new();
        }
        self.preferred_device_id = Some(device_id.clone());
        *selected_device_id = Some(device_id.clone());
        *feedback = None;
        *frame_seq = 0;
        if *permission == PermissionState::Granted {
            *status = CameraStatus::Starting;
            vec![
                CameraEffect::SavePrefs,
                CameraEffect::StopCapture,
                CameraEffect::StartCapture(Some(device_id), resolution),
            ]
        } else {
            vec![CameraEffect::SavePrefs]
        }
    }

    fn retry_capture(&mut self) -> Vec<CameraEffect> {
        let resolution = self.adjustments.resolution;
        let CameraPhase::Open {
            permission,
            devices,
            selected_device_id,
            status,
            feedback,
            frame_seq,
            ..
        } = &mut self.phase
        else {
            return Vec::new();
        };
        if *permission != PermissionState::Granted {
            return vec![CameraEffect::RequestPermission];
        }
        if devices.is_empty() {
            *status = CameraStatus::NoDevices;
            return Vec::new();
        }
        *status = CameraStatus::Starting;
        *feedback = None;
        *frame_seq = 0;
        vec![
            CameraEffect::StopCapture,
            CameraEffect::StartCapture(selected_device_id.clone(), resolution),
        ]
    }

    /// Validates structural invariants of the camera state machine.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.adjustments.check_invariants()?;
        match &self.phase {
            CameraPhase::Hidden => Ok(()),
            CameraPhase::Open {
                permission,
                devices,
                selected_device_id,
                adjustments,
                status,
                frame_seq,
                ..
            } => {
                adjustments.check_invariants()?;
                if let Some(id) = selected_device_id {
                    ensure(devices.iter().any(|d| &d.id == id), "CameraMachine", || {
                        format!("selected_device_id {id:?} missing from devices")
                    })?;
                }
                if *status == CameraStatus::Streaming {
                    ensure(
                        *permission == PermissionState::Granted,
                        "CameraMachine",
                        || "Streaming requires Granted camera permission".to_owned(),
                    )?;
                    ensure(*frame_seq > 0, "CameraMachine", || {
                        "Streaming requires frame_seq > 0".to_owned()
                    })?;
                }
                Ok(())
            }
        }
    }
}

fn initial_status(permission: PermissionState, devices: &[CameraDevice]) -> CameraStatus {
    if permission != PermissionState::Granted {
        CameraStatus::NeedsPermission
    } else if devices.is_empty() {
        CameraStatus::NoDevices
    } else {
        CameraStatus::Starting
    }
}

fn choose_device_id(devices: &[CameraDevice], preferred: Option<&str>) -> Option<String> {
    if let Some(pref) = preferred
        && devices.iter().any(|d| d.id == pref)
    {
        return Some(pref.to_owned());
    }
    devices
        .iter()
        .find(|d| d.is_default)
        .or_else(|| devices.first())
        .map(|d| d.id.clone())
}

#[cfg(test)]
mod tests {
    use gary_types::{
        CameraDevice, CameraPosition, CameraResolution, CameraSystemEffects, PermissionState,
    };
    use tear_pbt::prelude::*;

    use super::{
        CameraDropdown, CameraEffect, CameraEvent, CameraMachine, CameraPhase, CameraStatus,
    };
    use crate::image_ops::{CameraOverlayGuide, CameraRotation};

    fn sample_devices() -> Vec<CameraDevice> {
        vec![
            CameraDevice {
                id: "cam-builtin".to_owned(),
                name: "FaceTime HD Camera".to_owned(),
                is_default: true,
                position: CameraPosition::Front,
                center_stage_supported: true,
            },
            CameraDevice {
                id: "cam-usb".to_owned(),
                name: "Studio Camera".to_owned(),
                is_default: false,
                position: CameraPosition::External,
                center_stage_supported: false,
            },
        ]
    }

    #[tear_pbt::test]
    fn camera_lifecycle_dropdowns_prefs_and_stop_on_hide() {
        property(gens::constant(()), |_cx, ()| {
            let mut m = CameraMachine::new();
            prop_assert!(m.check_invariants().is_ok());

            let fx = m.step(CameraEvent::Toggle);
            prop_assert_eq!(fx, vec![CameraEffect::Show]);
            drop(m.step(CameraEvent::SetContext {
                permission: PermissionState::Granted,
                devices: sample_devices(),
            }));
            drop(m.step(CameraEvent::SetSystemEffects(CameraSystemEffects {
                center_stage_supported: true,
                center_stage_enabled: false,
                portrait_enabled: false,
                studio_light_enabled: false,
            })));

            // Opening a dropdown causes first Escape to close only the dropdown.
            drop(m.step(CameraEvent::ToggleDropdown(CameraDropdown::Device)));
            let esc1 = m.step(CameraEvent::Dismiss);
            prop_assert!(esc1.is_empty());
            prop_assert!(m.is_open());

            drop(m.step(CameraEvent::FrameReceived));

            prop_assert_eq!(
                m.step(CameraEvent::SetGuide(CameraOverlayGuide::Center)),
                vec![CameraEffect::SavePrefs]
            );
            prop_assert_eq!(
                m.step(CameraEvent::SetRotation(CameraRotation::Deg180)),
                vec![CameraEffect::SavePrefs]
            );
            prop_assert_eq!(
                m.step(CameraEvent::SetResolution(CameraResolution::Hd1080)),
                vec![
                    CameraEffect::SavePrefs,
                    CameraEffect::StopCapture,
                    CameraEffect::StartCapture(
                        Some("cam-builtin".to_owned()),
                        CameraResolution::Hd1080,
                    )
                ]
            );

            let sw = m.step(CameraEvent::NextCamera);
            prop_assert_eq!(
                sw,
                vec![
                    CameraEffect::SavePrefs,
                    CameraEffect::StopCapture,
                    CameraEffect::StartCapture(
                        Some("cam-usb".to_owned()),
                        CameraResolution::Hd1080
                    )
                ]
            );
            prop_assert_eq!(m.preferred_device_id(), Some("cam-usb"));

            if let CameraPhase::Open { status, .. } = m.phase() {
                prop_assert_eq!(*status, CameraStatus::Starting);
            }
            let close = m.step(CameraEvent::Dismiss);
            prop_assert_eq!(close, vec![CameraEffect::StopCapture, CameraEffect::Hide]);
            prop_assert!(m.check_invariants().is_ok());
        })
        .check();
    }
}
