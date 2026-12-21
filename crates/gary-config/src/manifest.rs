//! Lean metadata descriptor for compiled-in Gary plugins.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use gary_types::{
    CapabilityName, InvariantViolation, MediaKey, PluginId, SurfaceName, Topic, ensure,
};
use serde::Serialize;

/// Validation error while constructing a compiled-in [`PluginManifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    InvalidId(String),
    CapabilityWithoutHostService(CapabilityName),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(id) => write!(f, "invalid plugin id \"{id}\""),
            Self::CapabilityWithoutHostService(c) => {
                write!(
                    f,
                    "capability {c} is topic-only and cannot be listed in capabilities"
                )
            }
        }
    }
}

impl Error for ManifestError {}

/// Metadata for a single compiled-in Gary plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: PluginId,
    pub name: String,
    pub capabilities: BTreeSet<CapabilityName>,
    pub subscribes: BTreeSet<Topic>,
    pub media_keys: BTreeSet<MediaKey>,
    pub surfaces: BTreeSet<SurfaceName>,
    pub has_bar_item: bool,
    pub is_osd: bool,
}

impl PluginManifest {
    /// Builds a validated manifest for a compiled-in plugin.
    #[expect(
        clippy::too_many_arguments,
        reason = "flat metadata constructor keeps fields explicit without a builder type"
    )]
    pub fn builtin(
        id: PluginId,
        name: impl Into<String>,
        capabilities: BTreeSet<CapabilityName>,
        subscribes: BTreeSet<Topic>,
        media_keys: BTreeSet<MediaKey>,
        surfaces: BTreeSet<SurfaceName>,
        has_bar_item: bool,
        is_osd: bool,
    ) -> Result<Self, ManifestError> {
        for &cap in &capabilities {
            if !cap.has_host_service() {
                return Err(ManifestError::CapabilityWithoutHostService(cap));
            }
        }
        let raw_name = name.into();
        let display_name = if raw_name.trim().is_empty() {
            id.to_string()
        } else {
            raw_name
        };
        Ok(Self {
            id,
            name: display_name,
            capabilities,
            subscribes,
            media_keys,
            surfaces,
            has_bar_item,
            is_osd,
        })
    }

    /// Verifies structural invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        for &cap in &self.capabilities {
            ensure(cap.has_host_service(), "PluginManifest", || {
                format!("topic-only capability {cap} in capabilities")
            })?;
        }
        Ok(())
    }
}
