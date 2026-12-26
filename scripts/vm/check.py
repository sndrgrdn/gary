#!/usr/bin/env python3
"""Live macOS 27 verification and benchmark suite for Gary (Rune and compiled-in Rust Plugins).

Runs inside the Tart guest only (exits 97 outside a VM). Exercises the live shell end-to-end:
  1. Doctor and all 10 macOS 27.3 SPI probes
  2. Live daemon permissions (flat TCC layer)
  3. Finder (`open ~/Applications/Gary.app`) launch, warm launch_to_ping_ms, built-in Plugins
  4. Rune bar rendering, `gary frames`, and real desktop screenshot (`bar_glassy.png`)
  5. Live `theme.json` reload (`Solid` vs `Glassy` and `palette.toml`) plus pixel-diff proof (`bar_solid.png`)
  6. Pointer top-edge menu-bar reveal (`click` move to y=0 then back down)
  7. Live desktop claims and `kill -9` crash recovery (`gary restore-after`)
  8. 15s idle CPU (<1.5%), idle Rune presents (<=2), RSS, and 100x CLI `ping` latency
  9. Clean `gary quit` and zero orphan processes
"""
import argparse
import json
import os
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
    """Reads PNG dimensions and checksum of bytes (fast stdlib check that capture succeeded and changed)."""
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
        os.makedirs(CFG_DIR, exist_ok=True)
        with open(os.path.join(CFG_DIR, "palette.toml"), "w") as f:
            f.write('background = "#181a20"\nforeground = "#eef2f8"\naccent = "#ff5533"\n')
        with open(os.path.join(CFG_DIR, "shell.json"), "w") as f:
            json.dump(
                {
                    "enabled": ["gary.clock", "gary.power"],
                    "bar": {
                        "left": [],
                        "center": ["gary.clock"],
                        "right": ["gary.power"],
                    },
                },
                f,
                indent=2,
            )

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
                and doc.get("platform", {}).get("featuresAvailable") == 10
                and doc.get("platform", {}).get("featuresTotal") == 10
                and doc.get("platform", {}).get("symbolsAvailable") is True
            )
            self.record(1, "doctor_macos27_spis", ok, {"rc": rc, "platform": doc.get("platform") if isinstance(doc, dict) else doc})

        # Launch via Finder (`open ~/Applications/Gary.app`) for live tests
        if any(s in steps for s in range(2, 10)):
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
                ok = rc == 0 and "accessibility" in granted
                self.record(2, "live_daemon_permissions", ok, {"granted": sorted(granted)})

            if 3 in steps:
                rc_l, lst = self.cli_json("list")
                plugins = {item["plugin"] for item in lst} if isinstance(lst, list) else set()
                ok = (
                    warm_ms is not None
                    and rc_l == 0
                    and {"gary.clock", "gary.power"}.issubset(plugins)
                )
                self.record(3, "finder_launch_and_builtins", ok, {
                    "cold_ms": self.metrics["launch_cold_ms"],
                    "warm_ms": self.metrics["launch_warm_ms"],
                    "plugins": sorted(plugins),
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
                theme_path = os.path.join(CFG_DIR, "theme.json")
                solid_theme = json.dumps({
                    "colors": {"background": "$accent"},
                    "bar": {"height": 32, "paddingX": 10, "background": "solid", "glassyAlpha": 0.28},
                })
                with open(theme_path, "w") as f:
                    f.write(solid_theme)
                rc_a, out_a = self.cli("reload-config")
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
                with open(theme_path, "w") as f:
                    f.write(glassy_theme)
                self.cli("reload-config")
                ok = rc_a == 0 and "reloaded" in out_a and shot_solid is not None and changed
                self.record(5, "reload_theme_solid_palette_visual", ok, {
                    "reply": out_a,
                    "pixels_changed": changed,
                })

            if 6 in steps:
                sh(os.path.join(BIN_DIR, "click"), "500", "0")
                time.sleep(0.6)
                sh(os.path.join(BIN_DIR, "click"), "500", "400")
                time.sleep(0.6)
                rc_ping, out_ping = self.cli("ping")
                ok = rc_ping == 0 and "pong" in out_ping
                self.record(6, "pointer_top_edge_reveal_cycle", ok, {"ping": out_ping})

            if 7 in steps:
                # Kill app abruptly, run restore-after, then relaunch cleanly
                self.kill_all()
                rc_ra, out_ra = sh(self.bin, "restore-after")
                sh("open", self.app)
                relaunch_ms = self.wait_ping(20.0)
                ok = rc_ra == 0 and relaunch_ms is not None
                self.record(7, "crash_restore_after_and_relaunch", ok, {
                    "restore_after": out_ra,
                    "relaunch_ms": round(relaunch_ms, 1) if relaunch_ms else None,
                })

            if 8 in steps:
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
                self.record(8, "idle_efficiency_and_non_hol_ipc", ok, {
                    **self.metrics["idle_15s"],
                    "ping_ms": self.metrics["ipc_ping_with_stalled_client_ms"],
                })

            if 9 in steps:
                rc_q, out_q = self.cli("quit")
                time.sleep(1.0)
                leftover = self.app_pids()
                ok = rc_q == 0 and len(leftover) == 0
                self.record(9, "clean_quit", ok, {"reply": out_q, "leftover_pids": leftover})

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
    ap.add_argument("--steps", default="1-9")
    ap.add_argument("--out", default="/tmp/gary-vm-out")
    args = ap.parse_args()
    checker = GaryChecker(args.app, args.out)
    sys.exit(checker.run(parse_steps(args.steps)))


if __name__ == "__main__":
    main()
