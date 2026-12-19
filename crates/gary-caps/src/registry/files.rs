//! Sandboxed `@gary/files` host module and shared user path resolution helpers.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use gary_types::Platform;
use rune_psychoscript::{Host, HostCtx, JsResult, Val};

use crate::serialize_to_js as serialize_to_val;

pub(super) fn bind_files(files_root: &Path, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(4);
    let root_r = files_root.to_path_buf();
    let read = host.ctx().new_local_fn("readText", move |ctx, args| {
        let target = match ctx.with_str(args.get(0), |rel| safe_join(&root_r, rel)) {
            Some(Some(target)) => target,
            Some(None) => return Err(ctx.error("path escapes sandbox root")),
            None => return Err(ctx.type_error("files.readText expects a relative path string")),
        };
        match fs::read_to_string(&target) {
            Ok(text) => Ok(ctx.new_str(&text)),
            Err(e) => Err(ctx.error(&format!("read failed: {e}"))),
        }
    });
    let root_w = files_root.to_path_buf();
    let write = host.ctx().new_local_fn("writeText", move |ctx, args| {
        let target = match ctx.with_str(args.get(0), |rel| safe_join(&root_w, rel)) {
            Some(Some(target)) => target,
            Some(None) => return Err(ctx.error("path escapes sandbox root")),
            None => return Err(ctx.type_error("files.writeText expects a relative path string")),
        };
        if let Some(parent) = target.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            return Err(ctx.error(&format!("mkdir failed: {e}")));
        }
        let written = ctx
            .with_str(args.get(1), |text| fs::write(&target, text))
            .unwrap_or_else(|| fs::write(&target, ""));
        match written {
            Ok(()) => Ok(Val::from(true)),
            Err(e) => Err(ctx.error(&format!("write failed: {e}"))),
        }
    });
    let root_e = files_root.to_path_buf();
    let exists = host.ctx().new_local_fn("exists", move |ctx, args| {
        let found = ctx
            .with_str(args.get(0), |rel| {
                safe_join(&root_e, rel).is_some_and(|path| path.exists())
            })
            .unwrap_or(false);
        Ok(Val::from(found))
    });
    let root_l = files_root.to_path_buf();
    let list = host.ctx().new_local_fn("list", move |ctx, args| {
        let target = match ctx.with_str(args.get(0), |rel| {
            if rel.is_empty() {
                None
            } else {
                Some(safe_join(&root_l, rel))
            }
        }) {
            Some(Some(Some(path))) => path,
            Some(Some(None)) => return Err(ctx.error("path escapes sandbox root")),
            _ => root_l.clone(),
        };
        let mut names = Vec::new();
        if let Ok(rd) = fs::read_dir(&target) {
            for entry in rd.flatten() {
                if let Some(n) = entry.file_name().to_str() {
                    names.push(n.to_owned());
                }
            }
        }
        names.sort();
        serialize_to_val(ctx, &names)
    });
    host.ctx().obj_set_str(obj, "readText", read);
    host.ctx().obj_set_str(obj, "writeText", write);
    host.ctx().obj_set_str(obj, "exists", exists);
    host.ctx().obj_set_str(obj, "list", list);
    host.register_module("@gary/files", obj);
    Ok(())
}

pub(super) fn bind_clipboard(
    platform: &Arc<dyn Platform>,
    files_root: &Path,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(6);
    let p_read_text = Arc::clone(platform);
    let read_text = host.ctx().new_local_fn("readText", move |ctx, _args| {
        match p_read_text.read_clipboard_text() {
            Some(s) => Ok(ctx.new_str(&s)),
            None => Ok(Val::NULL),
        }
    });
    let p_read = Arc::clone(platform);
    let read = host.ctx().new_local_fn("read", move |ctx, _args| {
        serialize_to_val(ctx, &p_read.read_clipboard())
    });
    let p_write = Arc::clone(platform);
    let write = host.ctx().new_local_fn("writeText", move |ctx, args| {
        let concealed = args.get(1).as_bool().unwrap_or(false);
        let ok = ctx
            .with_str(args.get(0), |text| {
                p_write.write_clipboard_text_concealed(text, concealed)
            })
            .unwrap_or_else(|| p_write.write_clipboard_text_concealed("", concealed));
        Ok(Val::from(ok))
    });
    let p_img = Arc::clone(platform);
    let base_img = files_root.to_path_buf();
    let write_image = host.ctx().new_local_fn("writeImage", move |ctx, args| {
        let resolved = match ctx.with_str(args.get(0), |raw| resolve_user_path(&base_img, raw)) {
            Some(resolved) => resolved,
            None => return Err(ctx.type_error("clipboard.writeImage expects a path string")),
        };
        match p_img.write_clipboard_image(&resolved) {
            Ok(count) => Ok(count_object(ctx, count)),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    let p_files = Arc::clone(platform);
    let base_files = files_root.to_path_buf();
    let write_files = host.ctx().new_local_fn("writeFiles", move |ctx, args| {
        let argv = args.get(0);
        if !ctx.is_array(argv) {
            return Err(ctx.type_error("clipboard.writeFiles expects a non-empty string[]"));
        }
        let len = ctx.array_len(argv).unwrap_or(0);
        if len == 0 {
            return Err(ctx.error("clipboard.writeFiles requires at least one path"));
        }
        let mut paths = Vec::with_capacity(len);
        for index in 0..len {
            let item = ctx.array_get(argv, index).unwrap_or(Val::UNDEFINED);
            let Some(resolved) = ctx.with_str(item, |s| resolve_user_path(&base_files, s)) else {
                return Err(ctx.type_error("clipboard.writeFiles entries must be strings"));
            };
            paths.push(resolved);
        }
        match p_files.write_clipboard_files(&paths) {
            Ok(count) => Ok(count_object(ctx, count)),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    let p_snap = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p_snap.clipboard_snapshot())
    });
    host.ctx().obj_set_str(obj, "readText", read_text);
    host.ctx().obj_set_str(obj, "read", read);
    host.ctx().obj_set_str(obj, "writeText", write);
    host.ctx().obj_set_str(obj, "writeImage", write_image);
    host.ctx().obj_set_str(obj, "writeFiles", write_files);
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.register_module("@gary/clipboard", obj);
    Ok(())
}

fn count_object(ctx: &mut HostCtx<'_>, count: isize) -> Val {
    let obj = ctx.new_object(1);
    let count_val = Val::from(i64::try_from(count).unwrap_or(-1));
    ctx.obj_set_str(obj, "count", count_val);
    obj
}

/// Joins a relative path under `root`, rejecting absolute paths, `..` traversal, and any
/// symlink segment that could escape `root`.
pub(super) fn resolve_user_path(base: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        #[expect(
            clippy::disallowed_methods,
            reason = "resolves user-supplied ~/ paths for clipboard/screen artifacts"
        )]
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    let p = PathBuf::from(raw);
    if p.is_absolute() { p } else { base.join(p) }
}

fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut cur = canon_root.clone();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                if let Ok(meta) = fs::symlink_metadata(&cur) {
                    if meta.file_type().is_symlink() {
                        return None;
                    }
                    let resolved = fs::canonicalize(&cur).ok()?;
                    if !resolved.starts_with(&canon_root) {
                        return None;
                    }
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(cur)
}
