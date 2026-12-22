//! Persistent JSON store for Gary Camera device and preview/photo preferences.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::image_ops::CameraAdjustments;

/// User preferences persisted to `~/.config/gary/camera.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CameraPrefs {
    pub preferred_device_id: Option<String>,
    pub adjustments: CameraAdjustments,
}

impl CameraPrefs {
    /// Loads camera preferences from `path`, falling back to defaults on missing or corrupt JSON.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let Ok(mut prefs) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        if prefs
            .preferred_device_id
            .as_deref()
            .is_some_and(str::is_empty)
        {
            prefs.preferred_device_id = None;
        }
        prefs.adjustments.sanitize();
        prefs
    }

    /// Atomically writes camera preferences to `path` using streaming JSON + `sync_all`.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        gary_config::atomic::write_json_atomic(path, self)
            .map_err(|e| format!("save camera prefs: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use gary_types::CameraResolution;
    use tear_pbt::prelude::*;

    use super::CameraPrefs;
    use crate::image_ops::{CameraAdjustments, CameraOverlayGuide, CameraRotation};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    #[tear_pbt::test]
    fn camera_prefs_round_trip_sanitizes_and_recovers_from_corrupt_json() {
        property(gens::constant(()), |_cx, ()| {
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("gary-camera-prefs-{}-{id}", std::process::id()));
            drop(fs::remove_dir_all(&dir));
            let path = dir.join("camera.json");

            prop_assert_eq!(CameraPrefs::load(&path), CameraPrefs::default());

            let prefs = CameraPrefs {
                preferred_device_id: Some("cam-studio".to_owned()),
                adjustments: CameraAdjustments {
                    mirrored: false,
                    flip_vertical: true,
                    rotation: CameraRotation::Deg90,
                    zoom_pct: 175,
                    guide: CameraOverlayGuide::Thirds,
                    resolution: CameraResolution::Hd1080,
                },
            };
            prop_assert!(prefs.save(&path).is_ok());
            prop_assert_eq!(CameraPrefs::load(&path), prefs);

            drop(fs::write(&path, b"{corrupt"));
            prop_assert_eq!(CameraPrefs::load(&path), CameraPrefs::default());

            drop(fs::write(
                &path,
                br#"{"preferredDeviceId":"","adjustments":{"zoomPct":999,"exposure":-99}}"#,
            ));
            let sanitized = CameraPrefs::load(&path);
            prop_assert_eq!(sanitized.preferred_device_id, None);
            prop_assert_eq!(sanitized.adjustments.zoom_pct, 300);

            drop(fs::remove_dir_all(&dir));
        })
        .check();
    }
}
