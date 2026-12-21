//! Plugin manifest (schema v2) validation and compiled-in manifest builder.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use gary_types::{
    CapabilityName, Hotkey, InvariantViolation, MediaKey, PluginId, PluginKind, PluginOrigin,
    SurfaceName, Topic, ensure,
};
use serde::{Deserialize, Serialize};

/// Current manifest schema version.
pub const SCHEMA_VERSION: u32 = 2;

/// Validation error while loading a plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    InvalidJson(String),
    UnsupportedSchemaVersion(u32),
    InvalidId(String),
    ReservedId(PluginId),
    EmptyKinds,
    DuplicateKind(PluginKind),
    MissingEntryPoint(PluginKind),
    EntryPointWithoutKind(PluginKind),
    InvalidEntryPoint(String),
    UnknownCapability(String),
    CapabilityWithoutHostService(CapabilityName),
    UnknownTopic(String),
    KindNotListed {
        field: &'static str,
        kind: PluginKind,
    },
    SurfacesOutsideSurfaceKind(PluginKind),
    EmptySurfaces(PluginKind),
    DuplicateSurface(SurfaceName),
    InvalidHotkey {
        id: String,
        raw: String,
    },
    InvalidMediaKey(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid manifest JSON: {msg}"),
            Self::UnsupportedSchemaVersion(v) => {
                write!(
                    f,
                    "unsupported manifest schemaVersion {v} (expected {SCHEMA_VERSION})"
                )
            }
            Self::InvalidId(id) => write!(f, "invalid plugin id \"{id}\""),
            Self::ReservedId(id) => write!(f, "id {id} uses the reserved gary. namespace"),
            Self::EmptyKinds => f.write_str("kinds must not be empty"),
            Self::DuplicateKind(k) => write!(f, "kind {k} is listed twice"),
            Self::MissingEntryPoint(k) => write!(f, "missing entry point for kind {k}"),
            Self::EntryPointWithoutKind(k) => write!(f, "entry point {k} is not listed in kinds"),
            Self::InvalidEntryPoint(p) => write!(
                f,
                "entry point \"{p}\" must be a relative .ts/.tsx/.js/.jsx/.wasm path without '..'"
            ),
            Self::UnknownCapability(c) => write!(f, "unknown capability \"{c}\""),
            Self::CapabilityWithoutHostService(c) => {
                write!(
                    f,
                    "capability {c} is topic-only and cannot be listed in uses"
                )
            }
            Self::UnknownTopic(t) => write!(f, "unknown subscription topic \"{t}\""),
            Self::KindNotListed { field, kind } => {
                write!(f, "{field}.{kind} names a kind not listed in kinds")
            }
            Self::SurfacesOutsideSurfaceKind(k) => {
                write!(
                    f,
                    "surfaces.{k}: only panel, overlay, and menu have surfaces"
                )
            }
            Self::EmptySurfaces(k) => write!(f, "surfaces.{k} must list at least one surface"),
            Self::DuplicateSurface(s) => write!(
                f,
                "surface {s} belongs to two kinds; give each surface kind unique names"
            ),
            Self::InvalidHotkey { id, raw } => {
                write!(f, "hotkey \"{id}\" has invalid binding \"{raw}\"")
            }
            Self::InvalidMediaKey(raw) => write!(f, "unknown media key \"{raw}\""),
        }
    }
}

impl Error for ManifestError {}

/// Validated plugin manifest (schema v2) for Wasm Component and legacy PsychoScript plugins.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub schema_version: u32,
    pub id: PluginId,
    pub name: String,
    #[serde(skip_serializing)]
    pub origin: PluginOrigin,
    pub kinds: BTreeSet<PluginKind>,
    pub entry_points: BTreeMap<PluginKind, String>,
    pub uses: BTreeMap<PluginKind, BTreeSet<CapabilityName>>,
    pub subscribes: BTreeMap<PluginKind, BTreeSet<Topic>>,
    pub surfaces: BTreeMap<PluginKind, BTreeSet<SurfaceName>>,
    pub hotkeys: BTreeMap<String, Hotkey>,
    pub mediakeys: BTreeSet<MediaKey>,
    pub keep_loaded: BTreeSet<PluginKind>,
    #[serde(rename = "settings")]
    pub default_settings: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawManifest {
    schema_version: u32,
    id: String,
    #[serde(default)]
    name: Option<String>,
    kinds: Vec<PluginKind>,
    entry_points: BTreeMap<PluginKind, String>,
    #[serde(default)]
    uses: RawCapabilityMap,
    #[serde(default)]
    subscribes: RawTopicMap,
    #[serde(default)]
    surfaces: BTreeMap<PluginKind, Vec<SurfaceName>>,
    #[serde(default)]
    hotkeys: BTreeMap<String, String>,
    #[serde(default)]
    mediakeys: Vec<String>,
    #[serde(default)]
    keep_loaded: Vec<PluginKind>,
    #[serde(default)]
    settings: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum RawCapabilityMap {
    #[default]
    Empty,
    Flat(Vec<String>),
    ByKind(BTreeMap<PluginKind, Vec<String>>),
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum RawTopicMap {
    #[default]
    Empty,
    Flat(Vec<String>),
    ByKind(BTreeMap<PluginKind, Vec<String>>),
}

impl PluginManifest {
    /// Parses and validates a `manifest.json` document.
    pub fn parse_json(raw: &str, origin: PluginOrigin) -> Result<Self, ManifestError> {
        let parsed: RawManifest =
            serde_json::from_str(raw).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
        if parsed.schema_version != SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion(
                parsed.schema_version,
            ));
        }
        let id = PluginId::parse(&parsed.id).map_err(|_| ManifestError::InvalidId(parsed.id))?;
        if origin == PluginOrigin::User && id.is_reserved() {
            return Err(ManifestError::ReservedId(id));
        }
        if parsed.kinds.is_empty() {
            return Err(ManifestError::EmptyKinds);
        }
        let mut kinds = BTreeSet::new();
        for kind in parsed.kinds {
            if !kinds.insert(kind) {
                return Err(ManifestError::DuplicateKind(kind));
            }
        }
        for &kind in parsed.entry_points.keys() {
            if !kinds.contains(&kind) {
                return Err(ManifestError::EntryPointWithoutKind(kind));
            }
        }
        let mut entry_points = BTreeMap::new();
        for &kind in &kinds {
            let Some(path) = parsed.entry_points.get(&kind) else {
                return Err(ManifestError::MissingEntryPoint(kind));
            };
            if !is_valid_entry_point(path) {
                return Err(ManifestError::InvalidEntryPoint(path.clone()));
            }
            entry_points.insert(kind, path.clone());
        }

        let uses = resolve_uses(parsed.uses, &kinds)?;
        let subscribes = resolve_subscribes(parsed.subscribes, &kinds)?;

        let mut surfaces: BTreeMap<PluginKind, BTreeSet<SurfaceName>> = BTreeMap::new();
        let mut all_surfaces = BTreeSet::new();
        for (kind, names) in parsed.surfaces {
            if !kinds.contains(&kind) {
                return Err(ManifestError::KindNotListed {
                    field: "surfaces",
                    kind,
                });
            }
            if !kind.is_surface() {
                return Err(ManifestError::SurfacesOutsideSurfaceKind(kind));
            }
            if names.is_empty() {
                return Err(ManifestError::EmptySurfaces(kind));
            }
            let mut set = BTreeSet::new();
            for s in names {
                if !all_surfaces.insert(s.clone()) {
                    return Err(ManifestError::DuplicateSurface(s));
                }
                set.insert(s);
            }
            surfaces.insert(kind, set);
        }
        for &kind in &kinds {
            if kind.is_surface() && !surfaces.contains_key(&kind) {
                let main = SurfaceName::main();
                if !all_surfaces.insert(main.clone()) {
                    return Err(ManifestError::DuplicateSurface(main));
                }
                let mut set = BTreeSet::new();
                set.insert(main);
                surfaces.insert(kind, set);
            }
        }

        let mut hotkeys = BTreeMap::new();
        for (hk_id, binding) in parsed.hotkeys {
            if hk_id.trim().is_empty() || hk_id.chars().any(char::is_control) {
                return Err(ManifestError::InvalidHotkey {
                    id: hk_id,
                    raw: binding,
                });
            }
            let hk = Hotkey::parse(&binding).map_err(|_| ManifestError::InvalidHotkey {
                id: hk_id.clone(),
                raw: binding,
            })?;
            hotkeys.insert(hk_id, hk);
        }

        let mut mediakeys = BTreeSet::new();
        for raw_mk in parsed.mediakeys {
            let mk =
                MediaKey::parse(&raw_mk).map_err(|_| ManifestError::InvalidMediaKey(raw_mk))?;
            mediakeys.insert(mk);
        }

        let mut keep_loaded = BTreeSet::new();
        for kind in parsed.keep_loaded {
            if !kinds.contains(&kind) {
                return Err(ManifestError::KindNotListed {
                    field: "keepLoaded",
                    kind,
                });
            }
            keep_loaded.insert(kind);
        }

        let name = parsed
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| id.to_string());

        Ok(Self {
            schema_version: SCHEMA_VERSION,
            id,
            name,
            origin,
            kinds,
            entry_points,
            uses,
            subscribes,
            surfaces,
            hotkeys,
            mediakeys,
            keep_loaded,
            default_settings: parsed.settings,
        })
    }

    /// Builds a validated manifest for a compiled-in native Rust widget.
    #[allow(clippy::too_many_arguments)]
    pub fn builtin(
        id: PluginId,
        name: impl Into<String>,
        kinds: BTreeSet<PluginKind>,
        uses: BTreeMap<PluginKind, BTreeSet<CapabilityName>>,
        subscribes: BTreeMap<PluginKind, BTreeSet<Topic>>,
        mut surfaces: BTreeMap<PluginKind, BTreeSet<SurfaceName>>,
        mediakeys: BTreeSet<MediaKey>,
    ) -> Result<Self, ManifestError> {
        if kinds.is_empty() {
            return Err(ManifestError::EmptyKinds);
        }
        for (&kind, caps) in &uses {
            if !kinds.contains(&kind) {
                return Err(ManifestError::KindNotListed {
                    field: "uses",
                    kind,
                });
            }
            for &cap in caps {
                if !cap.has_host_service() {
                    return Err(ManifestError::CapabilityWithoutHostService(cap));
                }
            }
        }
        for &kind in subscribes.keys() {
            if !kinds.contains(&kind) {
                return Err(ManifestError::KindNotListed {
                    field: "subscribes",
                    kind,
                });
            }
        }
        let mut all_surfaces = BTreeSet::new();
        for (&kind, names) in &surfaces {
            if !kinds.contains(&kind) {
                return Err(ManifestError::KindNotListed {
                    field: "surfaces",
                    kind,
                });
            }
            if !kind.is_surface() {
                return Err(ManifestError::SurfacesOutsideSurfaceKind(kind));
            }
            if names.is_empty() {
                return Err(ManifestError::EmptySurfaces(kind));
            }
            for s in names {
                if !all_surfaces.insert(s.clone()) {
                    return Err(ManifestError::DuplicateSurface(s.clone()));
                }
            }
        }
        for &kind in &kinds {
            if kind.is_surface() && !surfaces.contains_key(&kind) {
                let main = SurfaceName::main();
                if !all_surfaces.insert(main.clone()) {
                    return Err(ManifestError::DuplicateSurface(main));
                }
                let mut set = BTreeSet::new();
                set.insert(main);
                surfaces.insert(kind, set);
            }
        }
        let entry_points = kinds
            .iter()
            .map(|&kind| (kind, "builtin".to_owned()))
            .collect();
        let raw_name = name.into();
        let display_name = if raw_name.trim().is_empty() {
            id.to_string()
        } else {
            raw_name
        };
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            id,
            name: display_name,
            origin: PluginOrigin::Builtin,
            kinds,
            entry_points,
            uses,
            subscribes,
            surfaces,
            hotkeys: BTreeMap::new(),
            mediakeys,
            keep_loaded: BTreeSet::new(),
            default_settings: BTreeMap::new(),
        })
    }

    /// Verifies every manifest structural invariant.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.schema_version == SCHEMA_VERSION,
            "PluginManifest",
            || format!("schema_version {} != {SCHEMA_VERSION}", self.schema_version),
        )?;
        ensure(!self.kinds.is_empty(), "PluginManifest", || {
            "kinds is empty".into()
        })?;
        ensure(
            self.origin == PluginOrigin::Builtin || !self.id.is_reserved(),
            "PluginManifest",
            || format!("user plugin uses reserved id {}", self.id),
        )?;
        ensure(
            self.entry_points.len() == self.kinds.len(),
            "PluginManifest",
            || "entry_points keys do not match kinds".into(),
        )?;
        for (&kind, path) in &self.entry_points {
            ensure(self.kinds.contains(&kind), "PluginManifest", || {
                format!("entry_point for unlisted kind {kind}")
            })?;
            ensure(is_valid_entry_point(path), "PluginManifest", || {
                format!("invalid entry point {path}")
            })?;
        }
        for (&kind, caps) in &self.uses {
            ensure(self.kinds.contains(&kind), "PluginManifest", || {
                format!("uses for unlisted kind {kind}")
            })?;
            for &cap in caps {
                ensure(cap.has_host_service(), "PluginManifest", || {
                    format!("topic-only capability {cap} in uses")
                })?;
            }
        }
        for &kind in self.subscribes.keys() {
            ensure(self.kinds.contains(&kind), "PluginManifest", || {
                format!("subscribes for unlisted kind {kind}")
            })?;
        }
        for &kind in &self.keep_loaded {
            ensure(self.kinds.contains(&kind), "PluginManifest", || {
                format!("keep_loaded lists unlisted kind {kind}")
            })?;
        }
        let mut seen_surfaces = BTreeSet::new();
        for (&kind, names) in &self.surfaces {
            ensure(
                kind.is_surface() && self.kinds.contains(&kind),
                "PluginManifest",
                || format!("invalid surface kind {kind}"),
            )?;
            ensure(!names.is_empty(), "PluginManifest", || {
                format!("empty surfaces for {kind}")
            })?;
            for s in names {
                ensure(seen_surfaces.insert(s), "PluginManifest", || {
                    format!("duplicate surface {s}")
                })?;
            }
        }
        for &kind in &self.kinds {
            if kind.is_surface() {
                ensure(self.surfaces.contains_key(&kind), "PluginManifest", || {
                    format!("surface kind {kind} has no surfaces entry")
                })?;
            }
        }
        for hk_id in self.hotkeys.keys() {
            ensure(
                !hk_id.trim().is_empty() && !hk_id.chars().any(char::is_control),
                "PluginManifest",
                || format!("invalid hotkey id \"{hk_id}\""),
            )?;
        }
        Ok(())
    }
}

fn is_valid_entry_point(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let segments: Vec<&str> = path.split('/').collect();
    !segments
        .iter()
        .any(|seg| seg.is_empty() || seg.trim().is_empty() || *seg == "." || *seg == "..")
}

fn resolve_uses(
    raw: RawCapabilityMap,
    kinds: &BTreeSet<PluginKind>,
) -> Result<BTreeMap<PluginKind, BTreeSet<CapabilityName>>, ManifestError> {
    let mut out = BTreeMap::new();
    match raw {
        RawCapabilityMap::Empty => {}
        RawCapabilityMap::Flat(list) => {
            let caps = parse_uses_list(&list)?;
            for &kind in kinds {
                out.insert(kind, caps.clone());
            }
        }
        RawCapabilityMap::ByKind(map) => {
            for (kind, list) in map {
                if !kinds.contains(&kind) {
                    return Err(ManifestError::KindNotListed {
                        field: "uses",
                        kind,
                    });
                }
                out.insert(kind, parse_uses_list(&list)?);
            }
        }
    }
    Ok(out)
}

fn parse_uses_list(list: &[String]) -> Result<BTreeSet<CapabilityName>, ManifestError> {
    let mut set = BTreeSet::new();
    for raw in list {
        let cap = CapabilityName::parse(raw)
            .map_err(|_| ManifestError::UnknownCapability(raw.clone()))?;
        if !cap.has_host_service() {
            return Err(ManifestError::CapabilityWithoutHostService(cap));
        }
        set.insert(cap);
    }
    Ok(set)
}

fn resolve_subscribes(
    raw: RawTopicMap,
    kinds: &BTreeSet<PluginKind>,
) -> Result<BTreeMap<PluginKind, BTreeSet<Topic>>, ManifestError> {
    let mut out = BTreeMap::new();
    match raw {
        RawTopicMap::Empty => {}
        RawTopicMap::Flat(list) => {
            let topics = parse_topic_list(&list)?;
            for &kind in kinds {
                out.insert(kind, topics.clone());
            }
        }
        RawTopicMap::ByKind(map) => {
            for (kind, list) in map {
                if !kinds.contains(&kind) {
                    return Err(ManifestError::KindNotListed {
                        field: "subscribes",
                        kind,
                    });
                }
                out.insert(kind, parse_topic_list(&list)?);
            }
        }
    }
    Ok(out)
}

fn parse_topic_list(list: &[String]) -> Result<BTreeSet<Topic>, ManifestError> {
    let mut set = BTreeSet::new();
    for raw in list {
        let topic = Topic::parse(raw).map_err(|_| ManifestError::UnknownTopic(raw.clone()))?;
        set.insert(topic);
    }
    Ok(set)
}
