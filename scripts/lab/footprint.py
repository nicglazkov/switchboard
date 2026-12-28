"""Read counters for chosen test processes. Never start, stop or inspect a chat."""
import argparse
import json
import re
import statistics
import subprocess
import sys
import time
from pathlib import Path


def read(*cmd):
    return subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          text=True, timeout=10, check=False).stdout


def seconds(value):
    days, _, clock = value.rpartition("-")
    total = 0.0
    for part in clock.split(":"):
        total = total * 60 + float(part)
    return int(days or 0) * 86400 + total


def processes(ids):
    # PID, cumulative CPU seconds, resident KiB. No arguments or environment.
    selected = ",".join(map(str, ids))
    if sys.platform == "win32":
        command = ("Get-Process -Id " + selected + " -ErrorAction SilentlyContinue | "
                   "ForEach-Object { '{0} {1} {2}' -f $_.Id,$_.TotalProcessorTime.Ticks,$_.WorkingSet64 }")
        rows = read("powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command)
        return {int(i): (int(t) / 10000000, int(m) / 1024) for i, t, m in
                (line.split() for line in rows.splitlines() if line.strip())}
    rows = read("ps", "-p", selected, "-o", "pid=,time=,rss=")
    return {int(i): (seconds(t), int(m)) for i, t, m in
            (line.split() for line in rows.splitlines() if line.strip())}


def counters():
    # Whole computer, not per process. Do not guess when the driver has no counter.
    if sys.platform == "darwin":
        gpu = re.findall(r'"Device Utilization %"\s*=\s*(\d+)', read("/usr/sbin/ioreg", "-r", "-c", "IOAccelerator", "-l"))
        battery = re.search(r"(\d+)%;\s*discharging", read("/usr/bin/pmset", "-g", "batt"))
        return max(map(int, gpu), default=None), int(battery[1]) if battery else None
    if sys.platform.startswith("linux"):
        gpu = [int(p.read_text(encoding='utf-8')) for p in Path("/sys/class/drm").glob("card*/device/gpu_busy_percent")]
        battery = [int(p.read_text(encoding='utf-8')) for p in Path("/sys/class/power_supply").glob("BAT*/capacity")
                   if (p.parent / "status").read_text(encoding='utf-8').strip() == "Discharging"]
        return max(gpu, default=None), statistics.mean(battery) if battery else None
    return None, None


def summary(samples):
    start, before, _, first = samples[0]
    end, after, _, last = samples[-1]
    # Refuse a partial interval instead of attributing a vanished process to sleep.
    if not before or any(set(row) != set(before) for _, row, _, _ in samples):
        raise ValueError("Process list changed. Take a new sample with the current IDs.")
    cpu = [after[i][0] - before[i][0] for i in before]
    if min(cpu) < 0 or end <= start:
        raise ValueError("Counters reset. Take a new sample.")
    rss = [sum(m for _, m in row.values()) / 1024 for _, row, _, _ in samples]
    gpu = [g for _, _, g, _ in samples if g is not None]
    drain = first - last if all(b is not None for _, _, _, b in samples) else None
    return dict(processes=len(before), seconds=round(end-start, 2),
                cpu_percent_one_core=round(100 * sum(cpu) / (end-start), 3),
                mean_rss_mib=round(statistics.mean(rss), 2), peak_rss_mib=round(max(rss), 2),
                system_gpu_percent=round(statistics.mean(gpu), 2) if gpu else None,
                battery_points_lost=drain)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pid", type=int, nargs="+")
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--power", action="store_true")
    args = parser.parse_args()
    ids = set(args.pid)
    if min(ids) <= 0 or args.seconds < 1:
        parser.error("Use positive process IDs and a duration of at least one second.")
    samples = []
    while True:
        row = processes(ids)
        if set(row) != ids:
            parser.error("A process is missing. Check the test process IDs.")
        at = time.monotonic()
        try:
            power = counters() if args.power else (None, None)
        except (OSError, ValueError, subprocess.TimeoutExpired):
            power = (None, None)
        samples.append((at, row, *power))
        left = args.seconds - (at - samples[0][0])
        if left <= 0:
            break
        time.sleep(min(30, left))
    print(json.dumps(summary(samples), indent=2))


if __name__ == "__main__":
    main()
