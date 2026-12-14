"""Benchmark packaged Rust against the original loopback simulator on macOS."""

import argparse
import ctypes as c
import http.client
import json
import os
import socket
import subprocess
import tempfile
import time
from contextlib import closing
from pathlib import Path
from statistics import median

root = Path(__file__).resolve().parents[2]
commands = {
    "Node": ["node", "rust/checks/original.cjs"],
    "Rust": ["rust/app/target/dist/valetudo"],
}
lib = c.CDLL("/usr/lib/libproc.dylib", use_errno=True)
timebase = (c.c_uint32 * 2)()
c.CDLL(None).mach_timebase_info(c.byref(timebase))


def sample(pid):
    stats = (c.c_uint64 * 20)()
    if lib.proc_pid_rusage(pid, 2, c.byref(stats)):
        raise OSError(c.get_errno(), "proc_pid_rusage")
    return (
        (stats[2] + stats[3]) * timebase[0] / timebase[1] / 1e6,
        stats[8] / 2**20,
        stats[9] / 2**20,
    )


def benchmark(name, folder, encoding):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(folder),
        "TMPDIR": str(folder),
        "PORT": str(port),
        "VALETUDO_HUMAN_READABLE_SYSTEM_ID": "valetudo-mock",
    }

    def get(conn, path):
        conn.request(
            "GET", "/api/v2/robot" + path, headers={"Accept-Encoding": encoding}
        )
        reply = conn.getresponse()
        data = reply.read()
        if reply.status != 200:
            raise RuntimeError((path, reply.status, data[:100]))
        if path and reply.getheader("Content-Encoding", "identity") != encoding:
            raise RuntimeError("unexpected response encoding")
        return len(data)

    t = time.monotonic()
    with subprocess.Popen(
        commands[name], cwd=root, env=env, stdout=subprocess.DEVNULL
    ) as p:
        try:
            while time.monotonic() - t < 12 and p.poll() is None:
                try:
                    with closing(
                        http.client.HTTPConnection("127.0.0.1", port, timeout=4)
                    ) as conn:
                        get(conn, "")
                    break
                except ConnectionRefusedError:
                    time.sleep(0.002)
            else:
                raise RuntimeError("startup failed")
            out = {"startup_ms": (time.monotonic() - t) * 1000}
            time.sleep(1)
            pre = sample(p.pid)
            time.sleep(4)
            idle = sample(p.pid)
            out.update(
                idle_cpu_ms=idle[0] - pre[0], idle_rss=idle[1], idle_footprint=idle[2]
            )
            with closing(
                http.client.HTTPConnection("127.0.0.1", port, timeout=8)
            ) as conn:
                for label, path, count in [
                    ("attrs", "/state/attributes", 1500),
                    ("map", "/state/map", 30),
                ]:
                    for _ in range(3):
                        get(conn, path)
                    before = sample(p.pid)
                    times = []
                    sizes = []
                    for _ in range(count):
                        start = time.monotonic()
                        sizes.append(get(conn, path))
                        times.append((time.monotonic() - start) * 1000)
                    after = sample(p.pid)
                    out.update(
                        {
                            label + "_median_ms": median(times),
                            label + "_p95_ms": sorted(times)[int(0.95 * count)],
                            label + "_bytes": median(sizes),
                            label + "_cpu_ms": after[0] - before[0],
                            label + "_rss": after[1],
                            label + "_footprint": after[2],
                        }
                    )
            return out
        finally:
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    p.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--encoding", choices=["identity", "gzip"], default="identity")
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    results = {k: [] for k in commands}
    for i in range(args.rounds):
        for k in list(commands) if i % 2 == 0 else list(reversed(commands)):
            with tempfile.TemporaryDirectory() as d:
                row = benchmark(k, Path(d), args.encoding)
                results[k].append(row)
                print(k, json.dumps(row), flush=True)
    for k, rows in results.items():
        print(
            "median",
            k,
            {key: round(median(r[key] for r in rows), 3) for key in rows[0]},
        )
