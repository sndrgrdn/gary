#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_macos::{RestoreState, SystemRestoreFile};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_file(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-macos-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("system-restore.json")
}

#[test]
fn restore_file_roundtrips_and_clears_hermetically() {
    let path = temp_file("restore");
    assert_eq!(SystemRestoreFile::read(&path).expect("missing"), None);

    let state = RestoreState {
        pid: 4242,
        menubar_hidden: true,
        dock_autohide_prior: Some(false),
    };
    SystemRestoreFile::write(&path, &state).expect("write");
    assert_eq!(SystemRestoreFile::read(&path).expect("read"), Some(state));

    SystemRestoreFile::clear(&path).expect("clear");
    assert_eq!(SystemRestoreFile::read(&path).expect("after clear"), None);
    drop(fs::remove_dir_all(path.parent().expect("parent")));
}

#[cfg(target_os = "macos")]
#[test]
fn readonly_macos_probes_succeed_without_mutating_host() {
    let symbols = gary_macos::spi::probe_private_symbols();
    assert_eq!(symbols.len(), 17);
    let resolved = symbols.iter().filter(|s| s.resolved).count();
    assert_eq!(resolved, 17, "expected all 17 private symbols on macOS 26");

    assert!(gary_macos::vision::vision_requests_available());

    let img = gary_macos::symbols::rasterize_sf_symbol("battery.100", 14.0, 2)
        .expect("battery.100 SF Symbol must rasterize");
    assert!(img.width > 0 && img.height > 0);
    assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);

    let sys = gary_macos::system::system_snapshot();
    assert!(sys.cpu_count >= 1);

    let displays = gary_macos::display::snapshot_displays();
    // Headless CI VMs may report 0 displays, desktop Macs report >= 1; either way, IDs are valid.
    for (idx, d) in displays.iter().enumerate() {
        assert_eq!(d.index, idx);
    }
}
