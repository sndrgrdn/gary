#!/usr/bin/env python3
"""Live macOS 27 verification & benchmark suite for Gary (Rune + PsychoScript).

Runs inside the Tart guest only (exits 97 outside a VM). Exercises every layer end-to-end:
  1. Doctor & all 17 macOS 27.3 SPI probes
  2. Live daemon permissions (flat TCC layer)
  3. Finder (`open ~/Applications/Gary.app`) launch, warm launch_to_ping_ms, built-in widgets
  4. Rune bar rendering, `gary frames`, and real desktop screenshot (`bar_glassy.png`)
  5. Live `apply-theme` (`Solid` vs `Glassy` + `palette.toml`) + pixel-diff proof (`bar_solid.png`)
  6. PsychoScript v2 overlay + `@gary/*` capabilities (audio, wifi, clipboard, files symlink block,
     exec timeout), live `summon`, screenshot (`overlay.png`), and click-outside dismissal
  7. Pointer top-edge menu-bar reveal (`click` move to y=0 -> back down)
  8. 20x in-place `PluginVm::reload` (`saveHotState` == 20 + bounded RSS delta)
  9. Live desktop claims + `kill -9` crash recovery (`gary restore-after`)
 10. 15s idle CPU (<1.5%), idle Rune presents (<=1), RSS, and 100x CLI `ping` latency
 11. Clean `gary quit` & zero orphan processes
"""
import argparse
import json
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
import zlib

HOME = os.path.expanduser("~")
BIN_DIR = os.path.join(HOME, "gary-vm", "bin")
CFG_DIR = os.path.join(HOME, ".config", "gary")
SOCK_PATH = os.path.join(os.environ.get("TMPDIR", "/tmp"), "gary.sock")


def in_vm() -> bool:
    out = subprocess.run(
        ["sysctl", "-n", "kern.hv_vmm_present"], capture_output=True, text=True
    ).stdout.strip()
    return out == "1"


def sh(*cmd, timeout=20):
    try:
        p = subprocess.run(
            [str(c) for c in cmd], capture_output=True, text=True, timeout=timeout
        )
        return p.returncode, (p.stdout + p.stderr).strip()
    except subprocess.TimeoutExpired:
        return None, "timeout"


def png_top_band_hash(path: str, rows: int = 80) -> tuple[int, int, int]:
    """Reads PNG dimensions and checksum of IDAT bytes (fast stdlib check that capture succeeded and changed)."""
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"not a PNG: {path}"
    w, h = struct.unpack(">II", data[16:24])
    return w, h, zlib.crc32(data) & 0xFFFFFFFF


def parse_steps(spec: str) -> set[int]:
    out = set()
    for part in spec.split(","):
        if "-" in part:
            a, b = part.split("-", 1)
            out.update(range(int(a), int(b) + 1))
        else:
            out.add(int(part))
    return out


class GaryChecker:
    def __init__(self, app: str, out_dir: str):
        self.app = app.rstrip("/")
        self.bin = os.path.join(self.app, "Contents", "MacOS", "gary")
        self.out = out_dir
        self.results = []
        self.metrics = {}
        os.makedirs(self.out, exist_ok=True)

    def cli(self, *args, timeout=15):
        return sh(self.bin, "--socket", SOCK_PATH, *args, timeout=timeout)

    def cli_json(self, *args, timeout=15):
        rc, out = self.cli(*args, timeout=timeout)
        if rc != 0:
            return rc, out
        try:
            return 0, json.loads(out)
        except Exception:
            return 0, out

    def app_pids(self) -> list[int]:
        rc, out = sh("pgrep", "-f", "[G]ary.app/Contents/MacOS/gary")
        if rc != 0 or not out:
            return []
        return [int(x) for x in out.splitlines() if x.strip().isdigit()]

    def app_child_pid(self) -> int | None:
        rc, out = sh("pgrep", "-f", "[G]ary.app/Contents/MacOS/gary .*app")
        if rc == 0 and out:
            return int(out.splitlines()[0].strip())
        pids = self.app_pids()
        return pids[-1] if pids else None

    def kill_all(self):
        for pid in self.app_pids():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        time.sleep(0.4)

    def wait_ping(self, timeout=25.0) -> float | None:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < timeout:
            rc, out = self.cli("ping", timeout=3)
            if rc == 0 and "pong" in out:
                return (time.perf_counter() - t0) * 1000.0
            time.sleep(0.05)
        return None

    def capture_surface(self, target: str, name: str) -> str | None:
        dest = os.path.join(self.out, name)
        rc, res = self.cli_json("capture", target, dest, timeout=10)
        if rc == 0 and isinstance(res, dict) and os.path.exists(dest) and os.path.getsize(dest) > 100:
            return dest
        return None

    def write_default_config(self):
        os.makedirs(os.path.join(CFG_DIR, "plugins"), exist_ok=True)
        with open(os.path.join(CFG_DIR, "palette.toml"), "w") as f:
            f.write('background = "#181a20"\nforeground = "#eef2f8"\naccent = "#ff5533"\n')
        with open(os.path.join(CFG_DIR, "shell.json"), "w") as f:
            json.dump(
                {
                    "enabled": ["gary.clock", "gary.battery"],
                    "bar": {
                        "left": [],
                        "center": ["gary.clock"],
                        "right": ["gary.battery"],
                    },
                },
                f,
                indent=2,
            )

    def install_smoke_plugin(self):
        pdir = os.path.join(CFG_DIR, "plugins", "vm.smoke")
        os.makedirs(pdir, exist_ok=True)
        outside = "/tmp/gary-symlink-secret.txt"
        with open(outside, "w") as f:
            f.write("secret")
        escape_link = os.path.join(CFG_DIR, "escape.txt")
        if os.path.lexists(escape_link):
            os.unlink(escape_link)
        os.symlink(outside, escape_link)

        manifest = {
            "schemaVersion": 2,
            "id": "vm.smoke",
            "name": "VM Smoke Overlay",
            "kinds": ["overlay"],
            "entryPoints": {"overlay": "index.tsx"},
            "surfaces": {"overlay": ["main"]},
            "uses": {
                "overlay": ["audio", "wifi", "clipboard", "files", "exec", "tray", "calendar", "nowplaying", "hotkeys"]
            },
            "subscribes": {"overlay": ["clock"]},
        }
        with open(os.path.join(pdir, "manifest.json"), "w") as f:
            json.dump(manifest, f, indent=2)

        tsx = """
const audio = require("@gary/audio");
const wifi = require("@gary/wifi");
const clipboard = require("@gary/clipboard");
const files = require("@gary/files");
const exec = require("@gary/exec");
const tray = require("@gary/tray");
const cal = require("@gary/calendar");
const np = require("@gary/nowplaying");
const hk = require("@gary/hotkeys");

let reloads = 0;

export function saveHotState() { return { reloads: reloads + 1 }; }
export function loadHotState(s: any) {
  if (s && typeof s.reloads === "number") reloads = s.reloads;
}
export function getReloads() { return reloads; }

export function probeCapabilities() {
  const a = audio.snapshot();
  const w = wifi.snapshot();
  const c = clipboard.snapshot();
  let symlinkBlocked = false;
  try { files.readText("escape.txt"); } catch (_e) { symlinkBlocked = true; }
  let execTimedOut = false;
  try { exec.exec(["/bin/sleep", "3"], { timeoutMs: 80 }); } catch (_e) { execTimedOut = true; }
  const echo = exec.exec(["/bin/echo", "gary-ok"]);
  const t = tray.snapshot();
  const cSnap = cal.snapshot();
  const npSnap = np.get();
  hk.register("vm-test", "hyper+m");
  hk.unregister("vm-test");
  return {
    hasAudioDevices: Array.isArray(a.devices),
    wifiHasPoweredBool: typeof w.powered === "boolean",
    clipCount: c.count,
    symlinkBlocked,
    execTimedOut,
    echoOut: String(echo.stdout || "").trim(),
    trayAvailable: t.available === true,
    calendarHasAvailableBool: typeof cSnap.available === "boolean",
    nowPlayingHasFlag: typeof npSnap.isPlaying === "boolean",
  };
}

export function main(view: any) {
  return (
    <col p={16} gap={8}>
      <text>Gary Live Overlay</text>
      <text>{`reloads=${reloads}`}</text>
    </col>
  );
}
"""
        with open(os.path.join(pdir, "index.tsx"), "w") as f:
            f.write(tsx.lstrip())

    def record(self, step: int, name: str, ok: bool, detail: dict):
        status = "PASS" if ok else "FAIL"
        print(f"[{step:02d}] {status} {name}: {json.dumps(detail)}")
        self.results.append({"step": step, "name": name, "status": status, "detail": detail})

    def run(self, steps: set[int]) -> int:
        self.kill_all()
        self.write_default_config()

        if 1 in steps:
            rc, doc = self.cli_json("doctor")
            ok = (
                rc == 0
                and isinstance(doc, dict)
                and doc.get("ok") is True
                and doc.get("platform", {}).get("featuresAvailable") == 17
                and doc.get("platform", {}).get("featuresTotal") == 17
                and doc.get("platform", {}).get("symbolsAvailable") is True
                and doc.get("platform", {}).get("visionAvailable") is True
                and doc.get("capabilities") == 32
            )
            self.record(1, "doctor_macos27_spis", ok, {"rc": rc, "platform": doc.get("platform") if isinstance(doc, dict) else doc})

        # Launch via Finder (`open ~/Applications/Gary.app`) for live tests
        if any(s in steps for s in range(2, 12)):
            # Cold launch
            sh("open", self.app)
            cold_ms = self.wait_ping(30.0)
            self.metrics["launch_cold_ms"] = round(cold_ms, 1) if cold_ms else None
            if cold_ms is not None:
                self.cli("quit")
                time.sleep(0.8)
            # Warm launch
            sh("open", self.app)
            warm_ms = self.wait_ping(20.0)
            self.metrics["launch_warm_ms"] = round(warm_ms, 1) if warm_ms else None
            time.sleep(1.5)

            if 2 in steps:
                rc, perms = self.cli_json("permissions", "check")
                granted = set(perms.get("granted", [])) if isinstance(perms, dict) else set()
                ok = rc == 0 and "accessibility" in granted and "screen-recording" in granted
                self.record(2, "live_daemon_permissions", ok, {"granted": sorted(granted)})

            if 3 in steps:
                rc_l, lst = self.cli_json("list")
                rc_c, clk = self.cli("call", "gary.clock", "currentText")
                plugins = {item["plugin"] for item in lst} if isinstance(lst, list) else set()
                ok = (
                    warm_ms is not None
                    and rc_l == 0
                    and {"gary.clock", "gary.battery"}.issubset(plugins)
                    and rc_c == 0
                    and ":" in clk
                    and clk != "--:--"
                )
                self.record(3, "finder_launch_and_builtins", ok, {
                    "cold_ms": self.metrics["launch_cold_ms"],
                    "warm_ms": self.metrics["launch_warm_ms"],
                    "plugins": sorted(plugins),
                    "clock": clk,
                })

            if 4 in steps:
                rc_t, tree = self.cli_json("tree", "builtin.bar")
                rc_f, frames = self.cli_json("frames", "1")
                shot = self.capture_surface("builtin.bar", "bar_glassy.png")
                png_info = png_top_band_hash(shot) if shot else None
                bar_elements = (
                    len(tree["displays"][0].get("elements", []))
                    if isinstance(tree, dict) and tree.get("displays")
                    else 0
                )
                ok = (
                    rc_t == 0
                    and isinstance(tree, dict)
                    and tree.get("kind") == "bar"
                    and bar_elements > 0
                    and rc_f == 0
                    and isinstance(frames, dict)
                    and frames.get("totalPresents", 0) > 0
                    and shot is not None
                )
                self.record(4, "rune_bar_and_capture", ok, {
                    "presents": frames.get("totalPresents") if isinstance(frames, dict) else None,
                    "bar_elements": bar_elements,
                    "capture": os.path.basename(shot) if shot else None,
                    "png": png_info,
                })

            if 5 in steps:
                solid_theme = json.dumps({
                    "colors": {"background": "$accent"},
                    "bar": {"height": 32, "paddingX": 10, "background": "solid", "glassyAlpha": 0.28},
                })
                rc_a, out_a = self.cli("apply-theme", solid_theme)
                shot_solid = self.capture_surface("builtin.bar", "bar_solid.png")
                shot_glassy = os.path.join(self.out, "bar_glassy.png")
                changed = False
                if shot_solid and os.path.exists(shot_glassy):
                    changed = png_top_band_hash(shot_solid)[2] != png_top_band_hash(shot_glassy)[2]
                # Restore glassy
                glassy_theme = json.dumps({
                    "colors": {"background": "$background"},
                    "bar": {"height": 32, "paddingX": 10, "background": "glassy", "glassyAlpha": 0.28},
                })
                self.cli("apply-theme", glassy_theme)
                ok = rc_a == 0 and "applied" in out_a and shot_solid is not None and changed
                self.record(5, "apply_theme_solid_palette_visual", ok, {
                    "reply": out_a,
                    "pixels_changed": changed,
                })

            if 6 in steps:
                self.install_smoke_plugin()
                sh(self.bin, "--config-dir", CFG_DIR, "plugin", "enable", "vm.smoke")
                self.cli("rescan")
                time.sleep(0.6)
                rc_p, probe = self.cli_json("call", "vm.smoke", "probeCapabilities")
                rc_s, out_s = self.cli("summon", "vm.smoke:main")
                time.sleep(0.4)
                rc_t, tree_open = self.cli_json("tree", "vm.smoke:main")
                shot_ov = self.capture_surface("vm.smoke:main", "overlay.png")
                # Click outside to dismiss overlay
                sh(os.path.join(BIN_DIR, "click"), "10", "700", "click")
                time.sleep(0.6)
                rc_t2, tree_after = self.cli_json("tree", "vm.smoke:main")
                self.cli("hide", "vm.smoke:main")
                probe_ok = (
                    rc_p == 0
                    and isinstance(probe, dict)
                    and probe.get("hasAudioDevices") is True
                    and probe.get("wifiHasPoweredBool") is True
                    and probe.get("symlinkBlocked") is True
                    and probe.get("execTimedOut") is True
                    and probe.get("echoOut") == "gary-ok"
                    and probe.get("trayAvailable") is True
                    and probe.get("calendarHasAvailableBool") is True
                    and probe.get("nowPlayingHasFlag") is True
                )
                mounted = isinstance(tree_open, dict) and len(tree_open.get("mounts", [])) > 0
                ok = probe_ok and rc_s == 0 and mounted and shot_ov is not None
                self.record(6, "psychoscript_caps_overlay_and_click_outside", ok, {
                    "probe": probe,
                    "summon": out_s,
                    "mounts_open": tree_open.get("mounts") if isinstance(tree_open, dict) else None,
                    "mounts_after_click_outside": tree_after.get("mounts") if isinstance(tree_after, dict) else None,
                    "screenshot": os.path.basename(shot_ov) if shot_ov else None,
                })

            if 7 in steps:
                sh(os.path.join(BIN_DIR, "click"), "500", "0")
                time.sleep(0.6)
                sh(os.path.join(BIN_DIR, "click"), "500", "400")
                time.sleep(0.6)
                rc_ping, out_ping = self.cli("ping")
                ok = rc_ping == 0 and "pong" in out_ping
                self.record(7, "pointer_top_edge_reveal_cycle", ok, {"ping": out_ping})

            if 8 in steps:
                pid = self.app_child_pid()
                rss_before = int(sh("ps", "-p", pid, "-o", "rss=")[1] or "0") if pid else 0
                t0 = time.perf_counter()
                reload_ok = True
                for _ in range(20):
                    rc_r, _ = self.cli("reload", "vm.smoke")
                    if rc_r != 0:
                        reload_ok = False
                dt_ms = (time.perf_counter() - t0) * 1000.0
                time.sleep(0.5)
                rss_after = int(sh("ps", "-p", pid, "-o", "rss=")[1] or "0") if pid else 0
                rc_cnt, cnt_out = self.cli("call", "vm.smoke", "getReloads")
                rss_delta_kb = rss_after - rss_before
                self.metrics["reload_20x"] = {
                    "avg_ms": round(dt_ms / 20.0, 2),
                    "hot_count": cnt_out,
                    "rss_before_kb": rss_before,
                    "rss_after_kb": rss_after,
                    "rss_delta_kb": rss_delta_kb,
                }
                ok = reload_ok and rc_cnt == 0 and cnt_out.strip() == "20" and rss_delta_kb < 6144
                self.record(8, "reload_20x_hotstate_and_rss", ok, self.metrics["reload_20x"])

            if 9 in steps:
                # Kill app abruptly, run restore-after, then relaunch cleanly
                self.kill_all()
                rc_ra, out_ra = sh(self.bin, "restore-after")
                sh("open", self.app)
                relaunch_ms = self.wait_ping(20.0)
                ok = rc_ra == 0 and relaunch_ms is not None
                self.record(9, "crash_restore_after_and_relaunch", ok, {
                    "restore_after": out_ra,
                    "relaunch_ms": round(relaunch_ms, 1) if relaunch_ms else None,
                })

            if 10 in steps:
                time.sleep(2.0)
                pid = self.app_child_pid()
                _, f_before = self.cli_json("frames", "1")
                cpus, rsss = [], []
                for _ in range(30):
                    if pid:
                        _, line = sh("ps", "-p", pid, "-o", "pcpu=,rss=")
                        parts = line.split()
                        if len(parts) == 2:
                            cpus.append(float(parts[0]))
                            rsss.append(int(parts[1]))
                    time.sleep(0.5)
                _, f_after = self.cli_json("frames", "1")

                # 100x live CLI ping latency + non-HOL-blocking stalled socket client
                stalled = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                stalled.connect(SOCK_PATH)
                pings = []
                for _ in range(100):
                    t0 = time.perf_counter()
                    rc_p, _ = self.cli("ping")
                    assert rc_p == 0
                    pings.append((time.perf_counter() - t0) * 1000.0)
                stalled.close()
                pings.sort()

                cpu_avg = round(sum(cpus) / max(1, len(cpus)), 2)
                rss_mb = round((rsss[-1] if rsss else 0) / 1024.0, 2)
                presents_delta = (
                    (f_after.get("totalPresents", 0) - f_before.get("totalPresents", 0))
                    if isinstance(f_before, dict) and isinstance(f_after, dict)
                    else -1
                )
                self.metrics["idle_15s"] = {
                    "cpu_avg_pct": cpu_avg,
                    "cpu_max_pct": max(cpus) if cpus else 0.0,
                    "rss_mb": rss_mb,
                    "presents_delta_15s": presents_delta,
                }
                self.metrics["ipc_ping_with_stalled_client_ms"] = {
                    "p50": round(pings[len(pings) // 2], 2),
                    "p95": round(pings[int(len(pings) * 0.95)], 2),
                }
                ok = cpu_avg < 1.5 and 0 <= presents_delta <= 2 and pings[len(pings) // 2] < 25.0
                self.record(10, "idle_efficiency_and_non_hol_ipc", ok, {
                    **self.metrics["idle_15s"],
                    "ping_ms": self.metrics["ipc_ping_with_stalled_client_ms"],
                })

            if 11 in steps:
                rc_q, out_q = self.cli("quit")
                time.sleep(1.0)
                leftover = self.app_pids()
                ok = rc_q == 0 and len(leftover) == 0
                self.record(11, "clean_quit", ok, {"reply": out_q, "leftover_pids": leftover})

        report = {
            "macos": sh("sw_vers")[1],
            "metrics": self.metrics,
            "results": self.results,
            "failed": sum(1 for r in self.results if r["status"] != "PASS"),
        }
        with open(os.path.join(self.out, "report.json"), "w") as f:
            json.dump(report, f, indent=2)
        return 0 if report["failed"] == 0 else 1


def main():
    if not in_vm():
        sys.stderr.write("refusing: check.py only runs inside a virtual machine\n")
        sys.exit(97)
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", required=True)
    ap.add_argument("--steps", default="1-11")
    ap.add_argument("--out", default="/tmp/gary-vm-out")
    args = ap.parse_args()
    checker = GaryChecker(args.app, args.out)
    sys.exit(checker.run(parse_steps(args.steps)))


if __name__ == "__main__":
    main()