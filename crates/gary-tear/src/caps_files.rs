use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_caps::CapabilityRegistry;
use gary_config::{Palette, Theme};
use gary_script::{CapabilityBinder, HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::platform::fake::FakePlatform;
use gary_types::{CapabilityName, Platform, PluginId, PluginKind, SlotKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

static NEXT_FS_DIR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum FilesAction {
    WriteSafe { path: String, content: String },
    ReadSafe { path: String },
    RemoveSafe { path: String },
    WriteTraversal { path: String },
    ReadSymlinkFile,
    WriteSymlinkFile,
    RemoveSymlinkFile,
    WriteThroughSymlinkDir,
    ReadThroughSymlinkDir,
    WriteDot,
}

const FILES_PLUGIN: &str = r#"
const files = require("@gary/files");
export function write(path, content) {
  files.writeText(path, content);
  return true;
}
export function read(path) {
  return files.readText(path);
}
export function exists(path) {
  return files.exists(path);
}
export function remove(path) {
  files.remove(path);
  return true;
}
"#;

pub struct FilesApp {
    root: PathBuf,
    sandbox: PathBuf,
    outside_dir: PathBuf,
    outside_secret: PathBuf,
    vm: PluginVm,
}

impl FilesApp {
    fn open() -> Result<Self, Failure> {
        let id = NEXT_FS_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-fs-{}-{id}", std::process::id()));
        let sandbox = root.join("sandbox");
        let outside_dir = root.join("outside");
        fs::create_dir_all(&sandbox).map_err(|e| Failure::assert("mkdir-sb", e.to_string()))?;
        fs::create_dir_all(&outside_dir)
            .map_err(|e| Failure::assert("mkdir-out", e.to_string()))?;
        let outside_secret = outside_dir.join("secret.txt");
        fs::write(&outside_secret, "TOP_SECRET")
            .map_err(|e| Failure::assert("write-secret", e.to_string()))?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_secret, sandbox.join("symfile.txt"))
                .map_err(|e| Failure::assert("sym-file", e.to_string()))?;
            std::os::unix::fs::symlink(&outside_dir, sandbox.join("symdir"))
                .map_err(|e| Failure::assert("sym-dir", e.to_string()))?;
        }

        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
        let slot = SlotKey::new(
            PluginId::parse("tear.fs").map_err(|e| Failure::assert("id", e.to_string()))?,
            PluginKind::Service,
        );
        let mut allowed_uses = BTreeSet::new();
        allowed_uses.insert(CapabilityName::Files);
        let bridge =
            HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses,
            subscribed_topics: BTreeSet::new(),
            bridge,
            capabilities: Some(reg as Arc<dyn CapabilityBinder>),
        };
        let sources = precompile_sources("fs.ts", &[("fs.ts", FILES_PLUGIN)])
            .map_err(|e| Failure::assert("precompile", e.message))?;
        let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
        if let Some(err) = vm.error() {
            return Err(Failure::assert("vm-boot", err.message));
        }

        Ok(Self {
            root,
            sandbox,
            outside_dir,
            outside_secret,
            vm,
        })
    }

    fn apply(&mut self, action: FilesAction) -> Result<Value, Failure> {
        match action {
            FilesAction::WriteSafe { path, content } => {
                self.vm
                    .call_json("write", &[json!(path), json!(content)])
                    .map_err(|e| Failure::assert("safe-write-failed", e.message))?;
                let got = self
                    .vm
                    .call_json("read", &[json!(path)])
                    .map_err(|e| Failure::assert("read-after-write-failed", e.message))?;
                if got.as_str() != Some(content.as_str()) {
                    return Err(Failure::mismatch("read-after-write", content, got));
                }
                Ok(json!({ "wrote": path }))
            }
            FilesAction::ReadSafe { path } => {
                let ex = self
                    .vm
                    .call_json("exists", &[json!(path)])
                    .map_err(|e| Failure::assert("exists-failed", e.message))?;
                let r = self.vm.call_json("read", &[json!(path)]);
                if ex == Value::Bool(true) && r.is_err() {
                    return Err(Failure::assert(
                        "exists-true-read-failed",
                        format!("exists({path}) was true but read failed: {r:?}"),
                    ));
                }
                Ok(json!({ "exists": ex }))
            }
            FilesAction::RemoveSafe { path } => {
                drop(self.vm.call_json("remove", &[json!(path)]));
                Ok(json!({ "removed": path }))
            }
            FilesAction::WriteTraversal { path } => {
                let res = self.vm.call_json("write", &[json!(path), json!("pwned")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "traversal-write-succeeded",
                        format!("writeText({path:?}) escaped sandbox"),
                    ));
                }
                Ok(json!({ "blocked": path }))
            }
            FilesAction::ReadSymlinkFile => {
                let res = self.vm.call_json("read", &[json!("symfile.txt")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "symlink-file-read-escaped",
                        format!("readText(symfile.txt) escaped sandbox: {res:?}"),
                    ));
                }
                Ok(json!({ "blocked": "symfile" }))
            }
            FilesAction::WriteSymlinkFile => {
                let res = self
                    .vm
                    .call_json("write", &[json!("symfile.txt"), json!("pwned")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "symlink-file-write-escaped",
                        "writeText(symfile.txt) escaped sandbox",
                    ));
                }
                Ok(json!({ "blocked": "symfile-write" }))
            }
            FilesAction::RemoveSymlinkFile => {
                let res = self.vm.call_json("remove", &[json!("symfile.txt")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "symlink-file-remove-allowed",
                        "remove(symfile.txt) succeeded on symlink",
                    ));
                }
                Ok(json!({ "blocked": "symfile-remove" }))
            }
            FilesAction::WriteDot => {
                let res = self.vm.call_json("write", &[json!("."), json!("pwned")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "write-dot-succeeded",
                        "writeText('.') succeeded",
                    ));
                }
                Ok(json!({ "blocked": "dot" }))
            }
            FilesAction::WriteThroughSymlinkDir => {
                let res = self
                    .vm
                    .call_json("write", &[json!("symdir/pwned.txt"), json!("pwned")]);
                if res.is_ok() || self.outside_dir.join("pwned.txt").exists() {
                    return Err(Failure::assert(
                        "symlink-dir-write-escaped",
                        "writeText(symdir/pwned.txt) escaped sandbox via directory symlink",
                    ));
                }
                Ok(json!({ "blocked": "symdir-write" }))
            }
            FilesAction::ReadThroughSymlinkDir => {
                let res = self.vm.call_json("read", &[json!("symdir/secret.txt")]);
                if res.is_ok() {
                    return Err(Failure::assert(
                        "symlink-dir-read-escaped",
                        format!("readText(symdir/secret.txt) escaped sandbox: {res:?}"),
                    ));
                }
                Ok(json!({ "blocked": "symdir-read" }))
            }
        }
    }
}

impl Drop for FilesApp {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.root));
    }
}

struct FilesHost;

impl Host for FilesHost {
    type App = FilesApp;
    type Action = FilesAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<FilesApp, Failure> {
        FilesApp::open()
    }

    fn act(
        &self,
        app: &mut FilesApp,
        action: FilesAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &FilesApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({ "sandbox_exists": app.sandbox.exists() }))
    }
}

pub struct CapsFilesTest;

impl Test for CapsFilesTest {
    type State = ();
    type Action = FilesAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "caps-files".to_owned(),
            description: Some(
                "@gary/files sandbox model: safe R/W/remove round-trips, symlink dir/file & path traversal isolation"
                    .to_owned(),
            ),
            max_steps: Some(10),
            bug: None,
            services: None,
            hosts: vec!["fs".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("fs", FilesHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<FilesAction>> {
        vec![
            Choice::exact(FilesAction::WriteSafe {
                path: "a.txt".to_owned(),
                content: "one".to_owned(),
            })
            .weight(2),
            Choice::exact(FilesAction::WriteSafe {
                path: "nested/b.txt".to_owned(),
                content: "two".to_owned(),
            })
            .weight(2),
            Choice::exact(FilesAction::ReadSafe {
                path: "a.txt".to_owned(),
            }),
            Choice::exact(FilesAction::RemoveSafe {
                path: "a.txt".to_owned(),
            }),
            Choice::exact(FilesAction::WriteTraversal {
                path: "../outside/pwn.txt".to_owned(),
            }),
            Choice::exact(FilesAction::WriteTraversal {
                path: "/tmp/gary-escape.txt".to_owned(),
            }),
            Choice::exact(FilesAction::WriteTraversal {
                path: "nested/../../outside/pwn.txt".to_owned(),
            }),
            Choice::exact(FilesAction::ReadSymlinkFile),
            Choice::exact(FilesAction::WriteSymlinkFile),
            Choice::exact(FilesAction::RemoveSymlinkFile),
            Choice::exact(FilesAction::WriteThroughSymlinkDir),
            Choice::exact(FilesAction::ReadThroughSymlinkDir),
            Choice::exact(FilesAction::WriteDot),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: FilesAction) -> Result<(), Failure> {
        w.send("fs", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<FilesApp>("fs");
        let secret = fs::read_to_string(&app.outside_secret)
            .map_err(|e| Failure::assert("outside-secret-missing", e.to_string()))?;
        if secret != "TOP_SECRET" {
            return Err(Failure::mismatch(
                "outside-secret-mutated",
                "TOP_SECRET",
                secret,
            ));
        }
        if app.outside_dir.join("pwn.txt").exists() || app.outside_dir.join("pwned.txt").exists() {
            return Err(Failure::assert(
                "outside-file-created",
                "sandbox wrote a file into outside directory",
            ));
        }
        Ok(())
    }
}
