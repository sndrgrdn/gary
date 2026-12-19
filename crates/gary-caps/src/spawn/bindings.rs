//! JS host bindings for `@gary/exec.spawn`.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune_psychoscript::{Host, HostCtx, Val};

use super::{
    LineQueue, MAX_CONCURRENT_CHILDREN, SpawnPoll, SpawnTable, SpawnedChild, notify_waiter,
    spawn_line_reader,
};

impl SpawnPoll {
    pub(super) fn into_val(self, ctx: &mut HostCtx<'_>) -> Val {
        let out = ctx.new_object(4);
        let stdout = string_array(ctx, &self.stdout);
        let stderr = string_array(ctx, &self.stderr);
        let exited = Val::from(self.exited);
        let status = self.status.map_or(Val::NULL, Val::from);
        ctx.obj_set_str(out, "stdout", stdout);
        ctx.obj_set_str(out, "stderr", stderr);
        ctx.obj_set_str(out, "exited", exited);
        ctx.obj_set_str(out, "status", status);
        out
    }
}

const EXTRA_PATH_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// Builds a deduplicated `PATH` prepending `exe_dir`, `$HOME/.local/bin`, `/opt/homebrew/bin`,
/// and `/usr/local/bin` ahead of `existing_path`.
pub(crate) fn build_augmented_path(
    exe_dir: Option<&Path>,
    home: Option<&OsStr>,
    existing_path: Option<&OsStr>,
) -> OsString {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let mut push_unique = |path: PathBuf| {
        let bytes = path.as_os_str().as_encoded_bytes();
        if !bytes.is_empty() && !bytes.contains(&b':') && seen.insert(path.clone()) {
            ordered.push(path);
        }
    };

    if let Some(dir) = exe_dir {
        push_unique(dir.to_path_buf());
    }
    if let Some(home) = home
        && !home.is_empty()
    {
        push_unique(Path::new(home).join(".local/bin"));
    }
    for dir in EXTRA_PATH_DIRS {
        push_unique(PathBuf::from(dir));
    }
    if let Some(existing) = existing_path {
        for dir in std::env::split_paths(existing) {
            push_unique(dir);
        }
    }

    std::env::join_paths(ordered).unwrap_or_default()
}

pub(crate) fn resolve_spawn_path_from_env(explicit_path: Option<&OsStr>) -> OsString {
    if let Some(path) = explicit_path {
        return path.to_os_string();
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    #[expect(
        clippy::disallowed_methods,
        reason = "exec.spawn augments minimal LaunchAgent/Finder PATH using process HOME and PATH"
    )]
    let (home, existing_path) = (std::env::var_os("HOME"), std::env::var_os("PATH"));
    build_augmented_path(
        exe_dir.as_deref(),
        home.as_deref(),
        existing_path.as_deref(),
    )
}

/// Resolves a bare command name against `path` (anchoring relative `PATH` entries against `cwd`
/// when provided) so child lookup uses the child's effective `PATH` rather than the parent
/// process's minimal LaunchAgent/Finder `PATH`.
pub(crate) fn resolve_program_in_path(
    prog: &str,
    path: &OsStr,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    if prog.is_empty() || prog.contains('/') {
        return None;
    }
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let resolved_dir = if dir.is_relative()
            && let Some(base) = cwd
        {
            if base.is_relative() {
                std::env::current_dir()
                    .map_or_else(|_| base.join(&dir), |cur| cur.join(base).join(&dir))
            } else {
                base.join(&dir)
            }
        } else {
            dir
        };
        let candidate = resolved_dir.join(prog);
        if let Ok(meta) = candidate.metadata()
            && meta.is_file()
            && meta.permissions().mode() & 0o111 != 0
        {
            return Some(candidate);
        }
    }
    None
}

/// Parses a non-empty `string[]` argv argument shared by `@gary/exec.exec` and `@gary/exec.spawn`.
pub(crate) fn parse_argv(
    ctx: &mut HostCtx<'_>,
    arg: Val,
    fn_name: &str,
) -> Result<(String, Vec<String>), Val> {
    if !ctx.is_array(arg) {
        return Err(ctx.type_error(&format!("{fn_name} expects a non-empty string[] argv")));
    }
    let len = ctx.array_len(arg).unwrap_or(0);
    if len == 0 {
        return Err(ctx.error(&format!("{fn_name} argv must not be empty")));
    }
    let mut iter = 0..len;
    let Some(first_index) = iter.next() else {
        return Err(ctx.error(&format!("{fn_name} argv must not be empty")));
    };
    let first = ctx.array_get(arg, first_index).unwrap_or(Val::UNDEFINED);
    let Some(prog) = ctx.with_str(first, |s| s.to_owned()) else {
        return Err(ctx.type_error(&format!("{fn_name} argv elements must be strings")));
    };
    let mut rest = Vec::with_capacity(len.saturating_sub(1));
    for index in iter {
        let item = ctx.array_get(arg, index).unwrap_or(Val::UNDEFINED);
        let Some(text) = ctx.with_str(item, |s| s.to_owned()) else {
            return Err(ctx.type_error(&format!("{fn_name} argv elements must be strings")));
        };
        rest.push(text);
    }
    Ok((prog, rest))
}

fn string_array(ctx: &mut HostCtx<'_>, items: &[String]) -> Val {
    let arr = ctx.new_array(items.len());
    for item in items {
        let text = ctx.new_str(item);
        ctx.array_push(arr, text);
    }
    arr
}

/// Builds the `exec.spawn(argv, opts?)` host function backed by a per-VM process table that
/// automatically terminates any live child process groups when the VM drops.
pub(crate) fn make_spawn_fn(host: &mut Host<'_>, wake: Arc<dyn Fn() + Send + Sync>) -> Val {
    let table = Arc::new(Mutex::new(SpawnTable::new()));
    host.ctx().new_local_fn("spawn", move |ctx, args| {
        let (prog, rest) = parse_argv(ctx, args.get(0), "exec.spawn")?;

        let opts = args.get(1);
        let mut custom_env = Vec::new();
        let mut explicit_path: Option<OsString> = None;
        if let Some(env_val) = ctx.obj_get_str(opts, "env")
            && ctx.is_plain_object(env_val)
        {
            ctx.obj_for_each(env_val, |key, value| {
                ctx.with_str(value, |text| {
                    if key == "PATH" {
                        explicit_path = Some(OsString::from(text));
                    } else {
                        custom_env.push((key.to_owned(), text.to_owned()));
                    }
                });
            });
        }

        let cwd = ctx.obj_get_str(opts, "cwd").and_then(|cwd_val| {
            ctx.with_str(cwd_val, |s| (!s.is_empty()).then(|| PathBuf::from(s)))
                .flatten()
        });
        let effective_path = resolve_spawn_path_from_env(explicit_path.as_deref());
        let resolved_prog = match resolve_program_in_path(&prog, &effective_path, cwd.as_deref()) {
            Some(path) => path,
            None if explicit_path.is_some() && !prog.contains('/') => {
                return Err(ctx.error(&format!(
                    "exec.spawn failed: command not found in PATH: {prog}"
                )));
            }
            None => PathBuf::from(&prog),
        };

        let mut cmd = Command::new(resolved_prog);
        cmd.args(&rest)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        for (key, value) in custom_env {
            cmd.env(key, value);
        }
        cmd.env("PATH", &effective_path);

        let mut guard = table
            .lock()
            .map_err(|_| ctx.error("exec.spawn table lock poisoned"))?;
        guard.reap_finished_if_full();
        if guard.children.len() >= MAX_CONCURRENT_CHILDREN {
            return Err(ctx.error("exec.spawn reached concurrent process limit (16)"));
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| ctx.error(&format!("exec.spawn failed: {e}")))?;
        let id = guard.next_id;
        guard.next_id = guard.next_id.saturating_add(1);
        let stdin = child.stdin.take();
        let stdout_q = Arc::new(Mutex::new(LineQueue::new()));
        let stderr_q = Arc::new(Mutex::new(LineQueue::new()));
        let weak_table = Arc::downgrade(&table);
        let wake_for_readers = Arc::clone(&wake);
        let on_event: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |is_eof| {
            notify_waiter(&weak_table, id, &wake_for_readers, is_eof);
        });
        let stdout_thread = child
            .stdout
            .take()
            .map(|out| spawn_line_reader(out, Arc::clone(&stdout_q), Arc::clone(&on_event)));
        let stderr_thread = child
            .stderr
            .take()
            .map(|err| spawn_line_reader(err, Arc::clone(&stderr_q), Arc::clone(&on_event)));

        guard.children.insert(
            id,
            SpawnedChild::new(
                child,
                stdin,
                stdout_q,
                stderr_q,
                stdout_thread,
                stderr_thread,
            ),
        );
        drop(guard);

        let handle = ctx.new_object(7);
        let id_val = Val::from(id);
        ctx.obj_set_str(handle, "id", id_val);

        let t_write = Arc::clone(&table);
        let write_fn = ctx.new_local_fn("write", move |ctx, args| {
            let wrote = ctx.with_str(args.get(0), |text| {
                let Ok(mut guard) = t_write.lock() else {
                    return false;
                };
                guard
                    .children
                    .get_mut(&id)
                    .and_then(SpawnedChild::stdin_mut)
                    .is_some_and(|stdin| {
                        stdin.write_all(text.as_bytes()).is_ok() && stdin.flush().is_ok()
                    })
            });
            match wrote {
                Some(ok) => Ok(Val::from(ok)),
                None => Err(ctx.type_error("process.write expects a string")),
            }
        });

        let t_close = Arc::clone(&table);
        let close_fn = ctx.new_local_fn("closeStdin", move |_ctx, _args| {
            if let Ok(mut guard) = t_close.lock()
                && let Some(child) = guard.children.get_mut(&id)
            {
                child.close_stdin();
            }
            Ok(Val::UNDEFINED)
        });

        let t_poll = Arc::clone(&table);
        let poll_fn = ctx.new_local_fn("poll", move |ctx, _args| {
            let snap = t_poll
                .lock()
                .ok()
                .and_then(|mut guard| guard.children.get_mut(&id).map(SpawnedChild::poll))
                .unwrap_or_else(SpawnPoll::fallback);
            Ok(snap.into_val(ctx))
        });

        let t_wait = Arc::clone(&table);
        let wait_fn = ctx.new_local_fn("wait", move |ctx, args| {
            let timeout_ms = args
                .get(0)
                .as_i64()
                .map_or(5_000, |value| value.clamp(10, 30_000) as u64);
            #[expect(
                clippy::disallowed_methods,
                reason = "exec.spawn wait enforces bounded timeout against monotonic clock"
            )]
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let mut drain_deadline: Option<Instant> = None;
            loop {
                let (exited, readers_done) = t_wait
                    .lock()
                    .ok()
                    .and_then(|mut guard| {
                        guard.children.get_mut(&id).map(|child| {
                            child.refresh_exit();
                            (child.is_exited(), child.readers_finished())
                        })
                    })
                    .unwrap_or((true, true));
                if exited && readers_done {
                    break;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "exec.spawn wait checks bounded deadline"
                )]
                let now = Instant::now();
                if exited {
                    let cap = *drain_deadline
                        .get_or_insert_with(|| (now + Duration::from_millis(50)).min(deadline));
                    if now >= cap {
                        break;
                    }
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec.spawn wait gives readers brief grace to drain exited pipe"
                    )]
                    thread::sleep(Duration::from_millis(1));
                } else {
                    if now >= deadline {
                        break;
                    }
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec.spawn wait polls exit without busy spinning"
                    )]
                    thread::sleep(Duration::from_millis(5));
                }
            }
            let snap = t_wait
                .lock()
                .ok()
                .and_then(|mut guard| guard.children.get_mut(&id).map(SpawnedChild::poll))
                .unwrap_or_else(SpawnPoll::fallback);
            Ok(snap.into_val(ctx))
        });

        let t_next = Arc::clone(&table);
        let wake_for_next = Arc::clone(&wake);
        let next_fn = ctx.async_fn("next", move |ctx, _args, completer| {
            let immediate = {
                let Ok(mut guard) = t_next.lock() else {
                    completer.complete(SpawnPoll::fallback().into_data());
                    wake_for_next();
                    return Ok(());
                };
                let Some(child) = guard.children.get_mut(&id) else {
                    completer.complete(SpawnPoll::fallback().into_data());
                    wake_for_next();
                    return Ok(());
                };
                if let Some(snap) = child.poll_if_ready() {
                    Some(snap)
                } else if child.has_live_waiter() {
                    return Err(ctx.error("exec.spawn handle.next() already has a pending waiter"));
                } else {
                    child.waiter = Some(completer);
                    return Ok(());
                }
            };
            if let Some(snap) = immediate {
                completer.complete(snap.into_data());
                wake_for_next();
            }
            Ok(())
        });

        let t_kill = Arc::clone(&table);
        let wake_for_kill = Arc::clone(&wake);
        let kill_fn = ctx.new_local_fn("kill", move |_ctx, _args| {
            let detached = t_kill.lock().ok().and_then(|mut guard| {
                guard
                    .children
                    .get_mut(&id)
                    .map(SpawnedChild::kill_and_detach)
            });
            if let Some((threads, pending)) = detached {
                for handle in threads {
                    drop(handle.join());
                }
                if let Some((waiter, snap)) = pending {
                    waiter.complete(snap.into_data());
                    wake_for_kill();
                }
            }
            Ok(Val::UNDEFINED)
        });

        ctx.obj_set_str(handle, "write", write_fn);
        ctx.obj_set_str(handle, "closeStdin", close_fn);
        ctx.obj_set_str(handle, "poll", poll_fn);
        ctx.obj_set_str(handle, "next", next_fn);
        ctx.obj_set_str(handle, "wait", wait_fn);
        ctx.obj_set_str(handle, "kill", kill_fn);
        Ok(handle)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_entries(value: &OsStr) -> Vec<PathBuf> {
        std::env::split_paths(value).collect()
    }

    #[test]
    fn augmented_path_prepends_in_expected_order() {
        let joined = build_augmented_path(
            Some(Path::new("/Applications/Gary.app/Contents/MacOS")),
            Some(OsStr::new("/Users/tester")),
            Some(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin")),
        );
        assert_eq!(
            path_entries(&joined),
            vec![
                PathBuf::from("/Applications/Gary.app/Contents/MacOS"),
                PathBuf::from("/Users/tester/.local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/usr/sbin"),
                PathBuf::from("/sbin"),
            ]
        );
    }

    #[test]
    fn augmented_path_deduplicates_preserving_first_occurrence() {
        let joined = build_augmented_path(
            Some(Path::new("/opt/gary/bin")),
            Some(OsStr::new("/Users/tester")),
            Some(OsStr::new(
                "/usr/bin:/opt/homebrew/bin::/opt/gary/bin:/bin:/usr/bin:/Users/tester/.local/bin:/usr/local/bin:",
            )),
        );
        assert_eq!(
            path_entries(&joined),
            vec![
                PathBuf::from("/opt/gary/bin"),
                PathBuf::from("/Users/tester/.local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ]
        );
    }

    #[test]
    fn augmented_path_handles_missing_and_empty_inputs() {
        let joined = build_augmented_path(None, None, None);
        assert_eq!(
            path_entries(&joined),
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );

        let empty_home = build_augmented_path(
            Some(Path::new("/bin/gary")),
            Some(OsStr::new("")),
            Some(OsStr::new("/usr/bin")),
        );
        assert_eq!(
            path_entries(&empty_home),
            vec![
                PathBuf::from("/bin/gary"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
            ]
        );
    }

    #[test]
    fn augmented_path_skips_entries_containing_colons() {
        let joined = build_augmented_path(
            Some(Path::new("/bad:dir")),
            Some(OsStr::new("/Users/a:b")),
            Some(OsStr::new("/usr/bin:/bin")),
        );
        assert_eq!(
            path_entries(&joined),
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ]
        );
    }

    #[test]
    fn resolve_spawn_path_from_env_preserves_explicit_caller_override() {
        let explicit = OsStr::new("/custom/bin:/only/here");
        assert_eq!(resolve_spawn_path_from_env(Some(explicit)), explicit);

        let empty_override = OsStr::new("");
        assert_eq!(
            resolve_spawn_path_from_env(Some(empty_override)),
            empty_override
        );
    }
}
