"""Inspect and boot locally built Linux packages inside an offline container."""
from pathlib import Path
import http.client
import json
import os
import re
import subprocess
import sys
import tempfile
import time

variant = sys.argv[1]
arch = {'armv7': 'arm', 'armv7-lowmem': 'arm', 'aarch64': 'aarch64'}[variant]
machine, bits = ('ARM', '32') if arch == 'arm' else ('AArch64', '64')
folder = Path('/build/dist')
binary = folder/('valetudo-' + variant)
guard = folder/('valetudo-guard-' + variant)


def verify(path):
    headers = subprocess.check_output(['readelf', '-Whld', path], text=True)
    if not re.search(r'Machine:\s+' + machine + r'\s', headers) or 'ELF'+bits not in headers:
        raise ValueError('Unexpected architecture')
    if 'INTERP' in headers or '(NEEDED)' in headers:
        raise ValueError('Dynamic dependency in ' + path.name)
    if arch == 'arm':
        attributes = subprocess.check_output(['readelf', '-A', path], text=True)
        if 'hard-float ABI' not in headers or 'Tag_CPU_arch: v7' not in attributes:
            raise ValueError('Expected ARMv7 hard-float')
    print(path.name, 'ELF'+bits, machine, 'static', flush=True)


for executable in (binary, guard):
    verify(executable)
if sys.argv[2:] == ['--packed']:
    # The packager checks decompressed bytes against the ELF verified above.
    binary = binary.with_suffix('.upx')
with tempfile.TemporaryDirectory() as tmp:
    env = dict(HOME=tmp, TMPDIR=tmp, PORT='0', PATH=os.defpath)
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen(['qemu-'+arch, binary], stdout=log, stderr=log, env=env)
        try:
            deadline = time.monotonic()+45
            while time.monotonic() < deadline and process.poll() is None:
                data = os.pread(log.fileno(), 65536, 0)
                port = re.search(rb'running at http://127\.0\.0\.1:(\d+)', data)
                if port and b'HTTP simulator ready' in data:
                    break
                time.sleep(.1)
            else:
                raise RuntimeError(os.pread(log.fileno(), 4096, 0))
            for path in ('/api/v2/robot', '/api/v2/valetudo/version', '/', '/swagger/'):
                conn = http.client.HTTPConnection('127.0.0.1', int(port[1]), timeout=20)
                conn.request('GET', path)
                response = conn.getresponse()
                body = response.read()
                conn.close()
                if response.status != 200 or not body:
                    raise ValueError((path, response.status))
                if path.endswith('/robot') and json.loads(body)['implementation'] != 'MockValetudoRobot':
                    raise ValueError('Expected simulator')
                if path.endswith('/version') and json.loads(body)['commit'] != os.environ['VALETUDO_REVISION']:
                    raise ValueError('Stale metadata')
                if path == '/swagger/' and b'SwaggerUIBundle' not in body:
                    raise ValueError('Missing Swagger UI')
        finally:
            process.terminate()
            try:
                process.wait(15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
        if process.returncode:
            raise RuntimeError(process.returncode)
        print(variant, 'QEMU simulator, version, browser, Swagger and shutdown passed')
