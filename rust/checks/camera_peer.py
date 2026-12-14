"""Synthetic Duststreamer executable. Only the loopback destination is used."""
import json
import os
from pathlib import Path
import signal
import socket
import sys
import time

folder = Path(__file__).parent
mode = (folder / "mode").read_text()
options = dict(zip(sys.argv[1::2], sys.argv[2::2]))
assert options["--host"] == "127.0.0.1"
address = ("127.0.0.1", int(options["--port-ts"]))


def terminate(*_):
    (folder / "terminated").write_text(str(os.getpid()))
    if mode != "stubborn":
        sys.exit(0)


signal.signal(signal.SIGTERM, terminate)
with (folder / "starts").open("a") as output:
    print(json.dumps([os.getpid(), sys.argv[1:]]), file=output)
if mode == "exit":
    sys.exit(2)
if mode == "startup":
    # EOF on stdout is not a process exit or a PLAYING indication.
    os.close(1)
    time.sleep(25)
    sys.exit(1)
# Split the control messages across writes, with extra whitespace and noise.
sys.stdout.write("unrelated\n  PLAY")
sys.stdout.flush()
time.sleep(0.025)
print("ING  \r", flush=True)
if mode in ("error", "stubborn"):
    sys.stdout.write("ERR")
    sys.stdout.flush()
    time.sleep(0.025)
    print("OR: synthetic failure", flush=True)
    time.sleep(12)
elif mode == "silent":
    time.sleep(12)
else:
    stream = (folder / "stream").read_bytes()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        for _ in range(1000):
            for pos in range(0, len(stream), 1316):
                udp.sendto(stream[pos:pos+1316], address)
                time.sleep(0.01)
