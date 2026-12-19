//! Registry implementing [`gary_script::CapabilityBinder`] for all 32 Gary capabilities.
//!
//! Talks exclusively to Gary's pure [`Platform`] mapper and dedicated [`PermissionsPort`]—zero
//! macOS imports or `#[cfg(target_os = "macos")]` branches exist in this crate.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gary_script::CapabilityBinder;
use gary_types::{CapabilityName, Platform, SlotKey};
use rune_psychoscript::{Host, JsResult};

use crate::commands::CapCommand;
use crate::extra_caps;

mod desktop;
mod files;
mod screen;

/// Metadata summary describing one capability in Gary's 32-capability catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityInfo {
    pub name: CapabilityName,
    pub module_specifier: String,
    pub has_host_service: bool,
    pub has_topic: bool,
}

struct CommandQueue {
    items: Mutex<Vec<CapCommand>>,
    on_push: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl CommandQueue {
    fn new() -> Self {
        Self {
            items: Mutex::new(Vec::new()),
            on_push: Mutex::new(None),
        }
    }

    fn set_on_push(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_push.lock() {
            *slot = Some(cb);
        }
    }

    fn wake(&self) {
        let cb = self.on_push.lock().ok().and_then(|g| g.clone());
        if let Some(wake) = cb {
            wake();
        }
    }

    fn push(&self, cmd: CapCommand) {
        if let Ok(mut q) = self.items.lock() {
            q.push(cmd);
        }
        self.wake();
    }

    fn drain_into(&self, out: &mut Vec<CapCommand>) {
        out.clear();
        if let Ok(mut q) = self.items.lock() {
            out.append(&mut q);
        }
    }
}

/// Central capability binder shared across plugin VMs in a shell instance.
pub struct CapabilityRegistry {
    platform: Arc<dyn Platform>,
    files_root: PathBuf,
    commands: Arc<CommandQueue>,
}

impl CapabilityRegistry {
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, files_root: impl Into<PathBuf>) -> Self {
        Self {
            platform,
            files_root: files_root.into(),
            commands: Arc::new(CommandQueue::new()),
        }
    }

    /// Registers a wake callback invoked immediately whenever any plugin queues a host command.
    pub fn set_on_command(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        self.commands.set_on_push(cb);
    }

    /// Returns metadata for all 32 Gary capabilities in deterministic order.
    #[must_use]
    pub fn catalog() -> Vec<CapabilityInfo> {
        CapabilityName::ALL
            .into_iter()
            .map(|name| CapabilityInfo {
                name,
                module_specifier: format!("@gary/{}", name.as_str()),
                has_host_service: name.has_host_service(),
                has_topic: name.has_topic(),
            })
            .collect()
    }

    /// Drains all queued capability commands into `out`, reusing its allocation.
    pub fn drain_commands_into(&self, out: &mut Vec<CapCommand>) {
        self.commands.drain_into(out);
    }

    /// Drains all host commands queued by plugin VMs since the last drain.
    #[must_use]
    pub fn drain_commands(&self) -> Vec<CapCommand> {
        let mut out = Vec::new();
        self.drain_commands_into(&mut out);
        out
    }
}

impl CapabilityBinder for CapabilityRegistry {
    fn bind_capability(
        &self,
        cap: CapabilityName,
        slot: &SlotKey,
        host: &mut Host<'_>,
    ) -> JsResult<()> {
        if !cap.has_host_service() {
            return Ok(());
        }
        match cap {
            CapabilityName::Apps => extra_caps::bind_apps(&self.platform, host),
            CapabilityName::Audio => extra_caps::bind_audio(&self.platform, host),
            CapabilityName::Bluetooth => {
                extra_caps::bind_bluetooth(&self.platform, &slot.plugin.to_string(), host)
            }
            CapabilityName::Brightness => desktop::bind_brightness(&self.platform, host),
            CapabilityName::Clipboard => {
                files::bind_clipboard(&self.platform, &self.files_root, host)
            }
            CapabilityName::Dock => desktop::bind_dock(&self.platform, &self.commands, slot, host),
            CapabilityName::Exec => {
                let commands = Arc::clone(&self.commands);
                let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || commands.wake());
                extra_caps::bind_exec(host, wake)
            }
            CapabilityName::Files => files::bind_files(&self.files_root, host),
            CapabilityName::MenuBar => desktop::bind_menubar(&self.commands, slot, host),
            CapabilityName::Network => extra_caps::bind_network(host),
            CapabilityName::Notifications => {
                extra_caps::bind_notify("@gary/notifications", &self.platform, host)
            }
            CapabilityName::Notify => extra_caps::bind_notify("@gary/notify", &self.platform, host),
            CapabilityName::NowPlaying => extra_caps::bind_nowplaying(&self.platform, host),
            CapabilityName::Paste => extra_caps::bind_paste(&self.platform, host),
            CapabilityName::Permissions => desktop::bind_permissions(&self.platform, host),
            CapabilityName::Power => extra_caps::bind_power(&self.platform, host),
            CapabilityName::Screen => {
                screen::bind_screen(&self.platform, &self.files_root, &self.commands, slot, host)
            }
            CapabilityName::Toast => desktop::bind_toast(&self.commands, slot, host),
            CapabilityName::Vision => extra_caps::bind_vision(&self.platform, host),
            CapabilityName::Wallpaper => extra_caps::bind_wallpaper(&self.platform, host),
            CapabilityName::WiFi => extra_caps::bind_wifi(&self.platform, host),
            CapabilityName::Calendar => extra_caps::bind_calendar(&self.platform, host),
            CapabilityName::ColorPicker => extra_caps::bind_colorpicker(&self.platform, host),
            CapabilityName::Hotkeys => desktop::bind_hotkeys(&self.commands, slot, host),
            CapabilityName::HyperKey => desktop::bind_hyperkey(&self.commands, slot, host),
            CapabilityName::Tray => extra_caps::bind_tray(&self.platform, host),
            CapabilityName::Battery
            | CapabilityName::Clock
            | CapabilityName::Focus
            | CapabilityName::MediaKeys
            | CapabilityName::Session
            | CapabilityName::System => Ok(()),
        }
    }
}
