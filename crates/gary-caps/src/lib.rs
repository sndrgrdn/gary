#![forbid(unsafe_code)]

//! Capability controllers and `@gary/<name>` host module bindings for all 32 Gary capabilities.
//!
//! All OS operations go strictly through the injected [`gary_types::Platform`] mapper and
//! dedicated [`gary_types::PermissionsPort`]; shell-coordinated claims route through [`CapCommand`].

pub mod api;
pub mod commands;
mod extra_caps;
pub mod registry;
mod spawn;

pub use commands::{CapCommand, ToastLevel};
pub use registry::{CapabilityInfo, CapabilityRegistry};

pub(crate) fn serialize_to_js<T: serde::Serialize + ?Sized>(
    ctx: &mut rune_psychoscript::HostCtx<'_>,
    value: &T,
) -> Result<rune_psychoscript::Val, rune_psychoscript::Val> {
    gary_script::serialize_to_val(ctx, value).map_err(|err| err.to_val(ctx))
}
