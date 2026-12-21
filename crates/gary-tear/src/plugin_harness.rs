//! Shared hermetic `ShellDriver` harness for Tear plugin models.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_protocol::{Request, Response};
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_types::{
    DisplayId, DisplayInfo, Instant, Pid, Platform, PluginId, Rect, SurfaceAddress, WallTime,
};
use rune::ElementInfo;
use serde_json::Value;
use tear_host::Failure;

use crate::ui_check::{
    BAR_VIEWPORT, PANEL_VIEWPORT, SurfaceTarget, VisualOpts, check_surface_layout_only,
    check_surface_visuals,
};

static NEXT_HARNESS_DIR: AtomicU64 = AtomicU64::new(1);

const BAR_TARGET: &str = "builtin.bar";

pub(crate) struct PluginHarness {
    pub(crate) paths: GaryPaths,
    driver: Option<ShellDriver>,
    root: PathBuf,
    pub(crate) now_ms: u64,
}

impl Drop for PluginHarness {
    fn drop(&mut self) {
        if let Some(mut driver) = self.driver.take() {
            driver.drain_plugin_logs();
            drop(driver);
        }
        let _ignored = fs::remove_dir_all(&self.root);
    }
}

impl PluginHarness {
    pub(crate) fn boot(
        prefix: &str,
        config_json: &str,
        platform: Arc<dyn Platform>,
        pid: i32,
        before_boot: impl FnOnce(&GaryPaths) -> Result<(), Failure>,
    ) -> Result<Self, Failure> {
        let id = NEXT_HARNESS_DIR.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("gary-tear-{prefix}-{}-{id}", std::process::id()));
        let paths = GaryPaths::under_root(&root);
        fs::create_dir_all(&paths.config_dir)
            .map_err(|e| Failure::assert("mkdir-cfg", e.to_string()))?;
        fs::write(paths.shell_config(), config_json)
            .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;
        before_boot(&paths)?;

        let display = DisplayInfo {
            id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        };
        let driver = ShellDriver::boot(ShellDriverConfig {
            platform,
            drives_system: false,
            paths: paths.clone(),
            own_pid: Pid::new(pid).ok_or_else(|| Failure::assert("pid", "bad pid"))?,
            displays: vec![display],
            extra_builtins: Vec::new(),
        })
        .map_err(|e| Failure::assert("boot", e.to_string()))?;

        Ok(Self {
            paths,
            driver: Some(driver),
            root,
            now_ms: 10,
        })
    }

    pub(crate) fn now(&self) -> Instant {
        Instant::from_millis(self.now_ms)
    }

    pub(crate) fn driver(&self) -> &ShellDriver {
        #[expect(clippy::expect_used, reason = "driver is only taken during Drop")]
        self.driver.as_ref().expect("driver alive")
    }

    pub(crate) fn driver_mut(&mut self) -> &mut ShellDriver {
        #[expect(clippy::expect_used, reason = "driver is only taken during Drop")]
        self.driver.as_mut().expect("driver alive")
    }

    pub(crate) fn ipc(&mut self, request: Request) -> Result<Value, Failure> {
        self.now_ms += 10;
        let now = self.now();
        let wire = request
            .encode_line()
            .map_err(|e| Failure::assert("enc-ipc", e.to_string()))?;
        let raw = self
            .driver_mut()
            .handle_ipc_line(now, WallTime::EPOCH, &wire);
        let resp =
            Response::decode_line(&raw).map_err(|e| Failure::assert("dec-ipc", e.to_string()))?;
        let Response::Ok { value } = resp else {
            return Err(Failure::assert("ipc-err", format!("{resp:?}")));
        };
        Ok(value)
    }

    pub(crate) fn bar_elements(&mut self) -> Result<Vec<Value>, Failure> {
        let target = SurfaceAddress::parse(BAR_TARGET)
            .map_err(|e| Failure::assert("addr", e.to_string()))?;
        let value = self.ipc(Request::Tree { target })?;
        Ok(value["displays"][0]["elements"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    pub(crate) fn surface_elements(&mut self, target_str: &str) -> Result<Vec<Value>, Failure> {
        let target = SurfaceAddress::parse(target_str)
            .map_err(|e| Failure::assert("addr", e.to_string()))?;
        let value = self.ipc(Request::Tree { target })?;
        Ok(value["elements"].as_array().cloned().unwrap_or_default())
    }

    pub(crate) fn click(&mut self, target_str: &str, key: String) -> Result<Value, Failure> {
        let target = SurfaceAddress::parse(target_str)
            .map_err(|e| Failure::assert("addr", e.to_string()))?;
        self.ipc(Request::Click { target, key })
    }

    pub(crate) fn hover(&mut self, target_str: &str, key: String) -> Result<Value, Failure> {
        let target = SurfaceAddress::parse(target_str)
            .map_err(|e| Failure::assert("addr", e.to_string()))?;
        self.ipc(Request::Hover { target, key })
    }

    pub(crate) fn reload_config(&mut self, config_json: &str) -> Result<(), Failure> {
        fs::write(self.paths.shell_config(), config_json)
            .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;
        self.now_ms += 10;
        let now = self.now();
        self.driver_mut()
            .reload_from_disk(now, WallTime::EPOCH)
            .map_err(|e| Failure::assert("reload", e.to_string()))
    }

    pub(crate) fn check_plugin_invariants(
        &self,
        plugin_id: &str,
        expected_enabled: bool,
    ) -> Result<(), Failure> {
        self.driver()
            .check_invariants()
            .map_err(|v| Failure::assert("driver-invariants", v.to_string()))?;
        let id = PluginId::parse(plugin_id).map_err(|e| Failure::assert("id", e.to_string()))?;
        let actual = self.driver().has_plugin(&id);
        if actual != expected_enabled {
            return Err(Failure::mismatch(
                "plugin-presence",
                expected_enabled,
                actual,
            ));
        }
        Ok(())
    }

    pub(crate) fn check_bar_and_panel_visuals(
        &mut self,
        plugin_id: &str,
        panel: Option<&str>,
        opts: &VisualOpts<'_>,
    ) -> Result<Vec<ElementInfo>, Failure> {
        let bar_opts = VisualOpts::bar()
            .allow_marquee(opts.allow_marquee)
            .allow_text_cut(opts.allow_text_cut)
            .allow_empty(opts.allow_empty_surface);
        let bar_els = check_surface_visuals(
            &mut self.driver,
            SurfaceTarget::Bar(0),
            BAR_VIEWPORT,
            &bar_opts,
            &format!("{plugin_id}/bar"),
        )?;
        let Some(surface) = panel else {
            return Ok(bar_els);
        };
        check_surface_visuals(
            &mut self.driver,
            SurfaceTarget::Surface {
                plugin: plugin_id.to_owned(),
                surface: surface.to_owned(),
            },
            PANEL_VIEWPORT,
            opts,
            &format!("{plugin_id}/{surface}"),
        )
    }

    pub(crate) fn check_surface_visuals(
        &mut self,
        plugin_id: &str,
        surface: &str,
        viewport: (f32, f32),
        opts: &VisualOpts<'_>,
    ) -> Result<Vec<ElementInfo>, Failure> {
        check_surface_visuals(
            &mut self.driver,
            SurfaceTarget::Surface {
                plugin: plugin_id.to_owned(),
                surface: surface.to_owned(),
            },
            viewport,
            opts,
            &format!("{plugin_id}/{surface}"),
        )
    }

    pub(crate) fn check_surface_layout(
        &mut self,
        plugin_id: &str,
        surface: &str,
        viewport: (f32, f32),
        opts: &VisualOpts<'_>,
    ) -> Result<Vec<ElementInfo>, Failure> {
        check_surface_layout_only(
            &mut self.driver,
            SurfaceTarget::Surface {
                plugin: plugin_id.to_owned(),
                surface: surface.to_owned(),
            },
            viewport,
            opts,
            &format!("{plugin_id}/{surface}"),
        )
    }
}
