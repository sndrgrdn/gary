#![forbid(unsafe_code)]

//! Managed plugin package store: pure sync planning, deterministic manifest discovery, and atomic staging.

pub mod discovery;
pub mod plan;
pub mod store;

pub use discovery::{DiscoveredPlugin, DiscoveryError, discover_plugins};
pub use plan::{InstalledPackage, InstalledRegistry, SyncPlan, plan_sync};
pub use store::{PackageStore, StoreError};
