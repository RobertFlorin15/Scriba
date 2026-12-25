#!/usr/bin/env python3
"""Reproducible GUI benchmark comparing Scriba vs GNOME Files (Nautilus)."""

import argparse
import glob
import json
import os
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SCRATCH_DEFAULT = Path(
    "/home/robert/.gemini/antigravity/brain/89afe203-ff47-4c00-add6-988f813c802c/scratch/bench_results.json"
)
BENCH_ROOT = Path("/tmp/scriba-nautilus-bench")
EXTS = ["rs", "md", "txt", "png", "zip"]


def get_system_info(scriba_bin: Path, nautilus_bin: Path) -> dict:
    def cmd_out(cmd):
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=5)
            return (r.stdout or r.stderr).strip()
        except Exception as e:
            return str(e)

    os_name = "Linux"
    try:
        for line in Path("/etc/os-release").read_text().splitlines():
            if line.startswith("PRETTY_NAME="):
                os_name = line.split("=", 1)[1].strip('"')
                break
    except Exception:
        pass

    cpu_model = "Unknown"
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu_model = line.split(":", 1)[1].strip()
                break
    except Exception:
        pass

    mem_total_gib = 0.0
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                kb = int(line.split()[1])
                mem_total_gib = round(kb / (1024 * 1024), 1)
                break
    except Exception:
        pass

    gpus = []
    for line in cmd_out(["lspci"]).splitlines():
        if any(k in line.lower() for k in ("vga", "3d controller", "display controller")):
            gpus.append(line.split(": ", 1)[-1])

    def ldd_count(binary: Path) -> int:
        out = cmd_out(["ldd", str(binary)])
        return sum(1 for ln in out.splitlines() if "=>" in ln)

    naut_ver = ""
    for ln in cmd_out([str(nautilus_bin), "--version"]).splitlines():
        if "nautilus" in ln.lower() and not ln.startswith("**"):
            naut_ver = ln.strip()
            break

    return {
        "os": os_name,
        "kernel": os.uname().release,
        "cpu_model": cpu_model,
        "cpu_threads": os.cpu_count(),
        "ram_gib": mem_total_gib,
        "gpus": gpus,
        "session_type": os.environ.get("XDG_SESSION_TYPE", "unknown"),
        "scriba_version": cmd_out([str(scriba_bin), "--version"]),
        "scriba_binary_mib": round(scriba_bin.stat().st_size / (1024 * 1024), 2),
        "scriba_shared_libs": ldd_count(scriba_bin),
        "nautilus_version": naut_ver or "unknown",
        "nautilus_binary_mib": round(nautilus_bin.stat().st_size / (1024 * 1024), 2),
        "nautilus_shared_libs": ldd_count(nautilus_bin),
    }


def make_test_dirs(root: Path) -> dict[str, Path]:
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True, exist_ok=True)
    dirs = {}
    for label, count in [("small", 50), ("medium", 10_000), ("large", 50_000)]:
        d = root / label
        d.mkdir()
        subdirs = 5 if label == "small" else max(4, min(20, count // 1000))
        for i in range(subdirs):
            (d / f"folder_{i:02d}").mkdir()
        for i in range(count - subdirs):
            ext = EXTS[i % len(EXTS)]
            (d / f"entry_{i:05d}.{ext}").touch()
        dirs[label] = d
    return dirs


def make_isolated_xdg_config() -> Path:
    cfg_root = Path(tempfile.mkdtemp(prefix="scriba-bench-cfg-"))
    scriba_dir = cfg_root / "scriba"
    scriba_dir.mkdir(parents=True)
    (scriba_dir / "config.toml").write_text(
        'theme_mode = "delta-dark"\n'
        "show_hidden = false\n"
        "directories_first = true\n"
        'default_view = "grid"\n'
        "sidebar_visible = true\n"
        "preview_visible = false\n"
    )
    real_cfg = Path.home() / ".config"
    for name in ("user-dirs.dirs", "gtk-3.0"):
        src = real_cfg / name
        if src.exists():
            os.symlink(src, cfg_root / name)
    return cfg_root


def read_proc_metrics(pid: int) -> dict | None:
    try:
        stat_text = Path(f"/proc/{pid}/stat").read_text()
        rparen = stat_text.rfind(")")
        fields = stat_text[rparen + 2 :].split()
        utime = int(fields[11])
        stime = int(fields[12])
        clk = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
        cpu_ms = (utime + stime) * 1000.0 / clk

        rss_kb = 0
        threads = 0
        for ln in Path(f"/proc/{pid}/status").read_text().splitlines():
            if ln.startswith("VmRSS:"):
                rss_kb = int(ln.split()[1])
            elif ln.startswith("Threads:"):
                threads = int(ln.split()[1])

        pss_kb = rss_kb
        try:
            for ln in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
                if ln.startswith("Pss:"):
                    pss_kb = int(ln.split()[1])
                    break
        except Exception:
            pass

        return {
            "cpu_ms": cpu_ms,
            "rss_mib": rss_kb / 1024.0,
            "pss_mib": pss_kb / 1024.0,
            "threads": threads,
        }
    except FileNotFoundError:
        return None
    except Exception:
        return None


def stop_nautilus(nautilus_bin: Path):
    subprocess.run(
        [str(nautilus_bin), "-q"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=5,
    )
    for _ in range(20):
        r = subprocess.run(
            ["pgrep", "-x", "nautilus"], capture_output=True, text=True
        )
        if not r.stdout.strip():
            return
        time.sleep(0.1)
    subprocess.run(
        ["pkill", "-9", "-x", "nautilus"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    time.sleep(0.2)


def terminate_proc(proc: subprocess.Popen, is_nautilus: bool, nautilus_bin: Path):
    if is_nautilus:
        stop_nautilus(nautilus_bin)
    if proc.poll() is None:
        try:
            proc.terminate()
            proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
                proc.wait(timeout=2)
            except Exception:
                pass
    time.sleep(0.35)


def measure_wayland_run(
    cmd: list[str], env: dict, is_nautilus: bool, nautilus_bin: Path, target_label: str
) -> dict | None:
    if is_nautilus:
        stop_nautilus(nautilus_bin)
    t0 = time.monotonic()
    proc = subprocess.Popen(
        cmd,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        # Track the target process (nautilus may run directly as PID).
        target_pid = proc.pid
        prev_cpu_ms = None
        calm_since = None
        last_metrics = None
        settle_ms = None
        max_wait_s = 25.0
        min_wait_s = 1.6

        while True:
            elapsed_s = time.monotonic() - t0
            if proc.poll() is not None:
                print(
                    f"  [warn] {target_label} exited early rc={proc.returncode}",
                    file=sys.stderr,
                )
                return None
            m = read_proc_metrics(target_pid)
            if m is not None:
                last_metrics = m
                if prev_cpu_ms is not None and elapsed_s >= min_wait_s:
                    # 50ms poll interval => <0.5ms CPU means <1% of a core
                    if (m["cpu_ms"] - prev_cpu_ms) < 0.8:
                        if calm_since is None:
                            calm_since = time.monotonic()
                        elif time.monotonic() - calm_since >= 0.5:
                            settle_ms = (calm_since - t0) * 1000.0
                            break
                    else:
                        calm_since = None
                prev_cpu_ms = m["cpu_ms"]
            if elapsed_s >= max_wait_s:
                settle_ms = elapsed_s * 1000.0
                break
            time.sleep(0.05)

        if last_metrics is None:
            return None
        return {
            "settle_ms": round(settle_ms, 1),
            "cpu_ms": round(last_metrics["cpu_ms"], 1),
            "pss_mib": round(last_metrics["pss_mib"], 2),
            "rss_mib": round(last_metrics["rss_mib"], 2),
            "threads": last_metrics["threads"],
            "timed_out": (time.monotonic() - t0) >= max_wait_s,
        }
    finally:
        terminate_proc(proc, is_nautilus, nautilus_bin)


def _setup_xlib():
    auth_files = sorted(glob.glob(f"/run/user/{os.getuid()}/.mutter-Xwaylandauth.*"))
    if auth_files:
        os.environ["XAUTHORITY"] = auth_files[0]
    os.environ.setdefault("DISPLAY", ":0")
    cookie_hex = None
    try:
        from Xlib.xauth import Xauthority

        for _fam, _addr, _num, name, data in Xauthority(
            os.environ.get("XAUTHORITY", "")
        ).entries:
            if name == b"MIT-MAGIC-COOKIE-1":
                cookie_hex = data.hex()
                break
    except Exception:
        pass
    if cookie_hex:
        import Xlib.support.connect as conn
        import Xlib.support.unix_connect as uc

        fn = lambda *a: (b"MIT-MAGIC-COOKIE-1", bytes.fromhex(cookie_hex))
        uc.new_get_auth = fn
        uc.get_auth = fn
        conn.get_auth = lambda *a: fn(*a)
    from Xlib import display

    return display.Display()


def measure_x11_window_map(
    name: str,
    cmd: list[str],
    env: dict,
    title_substr: str,
    is_nautilus: bool,
    nautilus_bin: Path,
    runs: int = 5,
) -> dict | None:
    d = _setup_xlib()

    def existing_matching_ids() -> set[int]:
        ids = set()

        def walk(w):
            try:
                nm = w.get_wm_name() or ""
                if title_substr.lower() in nm.lower():
                    g = w.get_geometry()
                    if g.width > 100 and g.height > 100:
                        ids.add(w.id)
            except Exception:
                pass
            try:
                for c in w.query_tree().children:
                    walk(c)
            except Exception:
                pass

        walk(d.screen().root)
        return ids

    samples = []
    for i in range(runs):
        if is_nautilus:
            stop_nautilus(nautilus_bin)
        before = existing_matching_ids()
        t0 = time.monotonic()
        proc = subprocess.Popen(
            cmd,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        found_ms = None
        try:
            while time.monotonic() - t0 < 15.0:
                if proc.poll() is not None:
                    break
                cur = existing_matching_ids() - before
                if cur:
                    found_ms = (time.monotonic() - t0) * 1000.0
                    break
                time.sleep(0.01)
            if found_ms is not None:
                samples.append(found_ms)
                print(f"  [startup] {name} run {i+1}/{runs}: {found_ms:.1f} ms")
            else:
                print(f"  [startup] {name} run {i+1}/{runs}: TIMEOUT", file=sys.stderr)
        finally:
            terminate_proc(proc, is_nautilus, nautilus_bin)

    if not samples:
        return None
    return {
        "runs_ms": [round(x, 1) for x in samples],
        "median_ms": round(statistics.median(samples), 1),
        "min_ms": round(min(samples), 1),
        "max_ms": round(max(samples), 1),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--scriba", required=True, type=Path)
    parser.add_argument("--scriba-x11", type=Path, default=None)
    parser.add_argument("--nautilus", type=Path, default=Path("/usr/bin/nautilus"))
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--startup-runs", type=int, default=5)
    parser.add_argument("--out", type=Path, default=SCRATCH_DEFAULT)
    args = parser.parse_args()

    args.out.parent.mkdir(parents=True, exist_ok=True)
    scriba_bin = args.scriba.resolve()
    nautilus_bin = args.nautilus.resolve()
    scriba_x11 = args.scriba_x11.resolve() if args.scriba_x11 else None

    print("Collecting system metadata...")
    sysinfo = get_system_info(scriba_bin, nautilus_bin)
    print(json.dumps(sysinfo, indent=2))

    print(f"Preparing test directories in {BENCH_ROOT}...")
    test_dirs = make_test_dirs(BENCH_ROOT)
    iso_cfg = make_isolated_xdg_config()
    try:
        base_env = dict(os.environ)
        scriba_env = dict(base_env)
        scriba_env["XDG_CONFIG_HOME"] = str(iso_cfg)

        wayland_results = {}
        for label in ["small", "medium", "large"]:
            target = test_dirs[label]
            wayland_results[label] = {}
            for app_key, cmd, env, is_naut in [
                ("scriba", [str(scriba_bin), str(target)], scriba_env, False),
                (
                    "nautilus",
                    [str(nautilus_bin), "--new-window", str(target)],
                    base_env,
                    True,
                ),
            ]:
                runs_data = []
                for r in range(args.runs):
                    print(f"Wayland [{label}] {app_key} run {r+1}/{args.runs}...")
                    res = measure_wayland_run(
                        cmd, env, is_naut, nautilus_bin, f"{app_key}:{label}"
                    )
                    if res is not None:
                        print(f"  -> {res}")
                        runs_data.append(res)
                if runs_data:
                    wayland_results[label][app_key] = {
                        "settle_ms": round(
                            statistics.median([x["settle_ms"] for x in runs_data]), 1
                        ),
                        "cpu_ms": round(
                            statistics.median([x["cpu_ms"] for x in runs_data]), 1
                        ),
                        "pss_mib": round(
                            statistics.median([x["pss_mib"] for x in runs_data]), 2
                        ),
                        "rss_mib": round(
                            statistics.median([x["rss_mib"] for x in runs_data]), 2
                        ),
                        "threads": int(
                            round(statistics.median([x["threads"] for x in runs_data]))
                        ),
                        "runs": runs_data,
                    }

        startup_results = {}
        if scriba_x11 and scriba_x11.exists():
            small_dir = test_dirs["small"]
            s_x11_env = dict(scriba_env)
            s_x11_env["WAYLAND_DISPLAY"] = ""
            s_x11_env.setdefault("DISPLAY", ":0")
            n_x11_env = dict(base_env)
            n_x11_env["GDK_BACKEND"] = "x11"
            n_x11_env.setdefault("DISPLAY", ":0")

            print("Measuring cold XWayland window-map startup latency...")
            startup_results["scriba"] = measure_x11_window_map(
                "scriba",
                [str(scriba_x11), str(small_dir)],
                s_x11_env,
                "Scriba",
                False,
                nautilus_bin,
                runs=args.startup_runs,
            )
            startup_results["nautilus"] = measure_x11_window_map(
                "nautilus",
                [str(nautilus_bin), "--new-window", str(small_dir)],
                n_x11_env,
                "small",
                True,
                nautilus_bin,
                runs=args.startup_runs,
            )

        out_data = {
            "system": sysinfo,
            "wayland_gui": wayland_results,
            "startup_window_map_x11": startup_results,
        }
        args.out.write_text(json.dumps(out_data, indent=2))
        print(f"Saved results to {args.out}")
        print(json.dumps(out_data, indent=2))
    finally:
        stop_nautilus(nautilus_bin)
        shutil.rmtree(BENCH_ROOT, ignore_errors=True)
        shutil.rmtree(iso_cfg, ignore_errors=True)


if __name__ == "__main__":
    signal.signal(signal.SIGINT, lambda *_: sys.exit(130))
    main()
