//! Helper types, reference phase snapshots, and assertions for the `gary-launcher` Tear model.

use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_launcher::{
    BuiltInCommand, LauncherPhase, LauncherRow, LauncherSubView, MathResult, QuerySelection,
};
use tear_host::Failure;

static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new() -> Result<Self, Failure> {
        let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("gary-tear-launcher-{}-{seq}", std::process::id()));
        drop(fs::remove_dir_all(&dir));
        fs::create_dir_all(&dir).map_err(|e| Failure::assert("tempdir-create", e.to_string()))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RefPhase {
    Hidden,
    Open {
        query: String,
        selection: QuerySelection,
        selected: usize,
        confirming: Option<BuiltInCommand>,
    },
}

pub(super) struct StepSnapshot {
    pub(super) open: bool,
    pub(super) sub_view: LauncherSubView,
    pub(super) selected: usize,
    pub(super) confirming: Option<BuiltInCommand>,
    pub(super) results: Vec<LauncherRow>,
}

impl StepSnapshot {
    pub(super) fn from_phase(phase: &LauncherPhase, sub_view: LauncherSubView) -> Self {
        match phase {
            LauncherPhase::Hidden => Self {
                open: false,
                sub_view,
                selected: 0,
                confirming: None,
                results: Vec::new(),
            },
            LauncherPhase::Open {
                selected,
                confirming,
                results,
                ..
            } => Self {
                open: true,
                sub_view,
                selected: *selected,
                confirming: *confirming,
                results: results.clone(),
            },
        }
    }
}

pub(super) fn wrap_index(selected: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_i64 = i64::try_from(len).unwrap_or(1);
    let sel_i64 = i64::try_from(selected).unwrap_or(0);
    usize::try_from((sel_i64 + i64::from(delta)).rem_euclid(len_i64)).unwrap_or(0)
}

pub(super) fn utc_label(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let mins = offset_secs.unsigned_abs() / 60;
    format!("UTC{sign}{:02}:{:02}", mins / 60, mins % 60)
}

pub(super) fn expect_eq<T: PartialEq + Debug>(
    check: &str,
    want: &T,
    got: &T,
) -> Result<(), Failure> {
    if want == got {
        Ok(())
    } else {
        Err(Failure::mismatch(
            check,
            format!("{want:?}"),
            format!("{got:?}"),
        ))
    }
}

pub(super) fn assert_math(
    check: &str,
    actual: Option<&MathResult>,
    want: &str,
    suffix: bool,
) -> Result<(), Failure> {
    let ok = actual.is_some_and(|r| {
        if suffix {
            r.display.ends_with(want)
        } else {
            r.display == want
        }
    });
    if ok {
        Ok(())
    } else {
        Err(Failure::mismatch(check, want, format!("{actual:?}")))
    }
}

pub(super) fn confirm_on_submit(
    selected: usize,
    confirming: &mut Option<BuiltInCommand>,
    results: &[LauncherRow],
) {
    if let Some(LauncherRow::Command(cmd)) = results.get(selected)
        && cmd.needs_confirm()
        && *confirming != Some(*cmd)
    {
        *confirming = Some(*cmd);
    }
}
