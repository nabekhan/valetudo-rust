"""Run only inside the isolated target job with synthetic firmware on tmpfs."""
import http.client
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time

from mqtt_smoke import packet

variant = sys.argv[1]
if not Path('/.dockerenv').is_file() or not os.path.ismount('/etc/miio'):
    raise RuntimeError('Expected isolated firmware mount')
with Path('/etc/miio/device.conf').open('x') as firmware:
    firmware.write('did=9\nkey=test\nmodel=viomi.vacuum.v8\n')
address = socket.gethostbyname(socket.gethostname())
with tempfile.TemporaryDirectory() as tmp, socket.socket() as broker, \
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ntp, \
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as robot:
    for sock in (broker, ntp, robot):
        sock.bind(('127.0.0.1' if sock is robot else address, 0))
        sock.settimeout(30)
    broker.listen()
    root = Path(tmp)
    device, transport, config = [root/name for name in ('device', 'transport', 'config')]
    device.write_text('{"linuxDeviceInfo":true}')
    transport.write_text(json.dumps(dict(deviceId=9, localSecret='29'*16, cloudSecret='2a'*16,
                                         localPort=robot.getsockname()[1], cloudPort=0, uploadPort=0)))
    transport.chmod(0o600)
    settings = json.loads(Path('backend/lib/res/default_config.json').read_text())
    settings['mqtt']['enabled'] = True
    settings['mqtt']['connection'].update(host=address, port=broker.getsockname()[1])
    settings['ntpClient'].update(server=address, port=ntp.getsockname()[1])
    settings['networkAdvertisement']['enabled'] = False
    config.write_text(json.dumps(settings))
    # Only the correct variant is eligible. Wrong suffixes must disable updates.
    index = root/'valetudo-release.json'
    feed = json.loads(Path('/build/dist/valetudo-release.json').read_text())
    key = 'valetudo-' + variant
    feed['sha256sums'] = {key: feed['sha256sums'][key]}
    index.write_text(json.dumps(feed))
    index.chmod(0o600)
    env = dict(PATH=os.defpath, TMPDIR=tmp, HOME=tmp, PORT='0', VALETUDO_DEVICE_PATH=str(device),
               VALETUDO_CONFIG_PATH=str(config), VALETUDO_TRANSPORT_PATH=str(transport),
               VALETUDO_RUST_UPDATE=str(index))
    emulator = 'qemu-aarch64' if variant == 'aarch64' else 'qemu-arm'
    with tempfile.TemporaryFile() as log:
        child = subprocess.Popen([emulator, '/build/dist/valetudo-'+variant], env=env, stderr=log, stdout=log)
        try:
            deadline = time.monotonic()+40
            while time.monotonic() < deadline and child.poll() is None:
                data = os.pread(log.fileno(), 65536, 0)
                port = re.search(rb'running at http://127\.0\.0\.1:(\d+)', data)
                if port and b'HTTP interface listening' in data:
                    break
                time.sleep(.1)
            else:
                raise RuntimeError(os.pread(log.fileno(), 2048, 0))

            def get(path):
                conn = http.client.HTTPConnection(address, int(port[1]), timeout=5)
                conn.request('GET', '/api/v2/'+path)
                response = conn.getresponse()
                assert response.status == 200, response.status
                result = json.loads(response.read())
                conn.close()
                return result

            assert get('robot')['implementation'] == 'ViomiV8ValetudoRobot'
            assert get('updater/state')['__class'] == 'ValetudoUpdaterIdleState'
            assert b'Native update index rejected' not in os.pread(log.fileno(), 65536, 0)
            assert robot.recv(1024) == bytes.fromhex('21310020' + 'ff'*28)
            client, _ = broker.accept()
            with client, client.makefile('rb') as stream:
                client.settimeout(10)
                assert packet(stream)[0] == 0x10
                client.sendall(bytes.fromhex('20020000'))
                request, peer = ntp.recvfrom(1024)
                assert request == bytes([27])+bytes(47)
                ntp.sendto(bytes(32)+struct.pack('!IIII', 2208988810, 0, 2**31, 0), peer)
                for _ in range(100):
                    state = get('ntpclient/status')['state']
                    if state['__class'] == 'ValetudoNTPClientSyncedState':
                        break
                    time.sleep(.05)
                assert state['timestamp'] == '1970-01-01T00:00:10.500Z', state
        finally:
            child.terminate()
            try:
                child.wait(timeout=15)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
        assert child.returncode == 0
        print(variant, 'private LAN HTTP, MQTT CONNECT, NTP sync, firmware selection and native index passed')
