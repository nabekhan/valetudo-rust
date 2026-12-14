"""Feed an MQTT command to the native service and observe the change over HTTP."""
import json
import socket
import tempfile
import time
from pathlib import Path

from smoke import ROOT, call, simulator


def packet(stream):
    control = stream.read(1)
    assert control, "unexpected broker disconnect"
    size = 0
    for power in range(4):
        digit = stream.read(1)[0]
        size += (digit & 127) << (power*7)
        if digit < 128:
            data = stream.read(size)
            assert len(data) == size
            return control[0], data
    raise AssertionError('invalid MQTT header')


def serve(peer, port):
    topic = b'valetudo/fixture/BasicControlCapability/operation/set'
    with peer.makefile('rb') as stream:
        control, data = packet(stream)
        assert control == 0x10 and b'MQTT' in data
        peer.sendall(bytes.fromhex('20 02 00 00'))
        subscribed = False
        deadline = time.monotonic() + 18
        while time.monotonic() < deadline:
            control, data = packet(stream)
            if control == 0x82:
                i = 2
                grants = bytearray()
                while i < len(data):
                    n = int.from_bytes(data[i:i+2],'big')
                    if data[i+2:i+2+n] == topic:
                        subscribed = True
                    grants.append(data[i+2+n])
                    i += n + 3
                assert len(grants) < 126
                peer.sendall(bytes([0x90,2+len(grants)])+data[:2]+grants)
            elif control >> 4 == 3:
                start = 2+int.from_bytes(data[:2],'big')
                name = data[2:start]
                if control & 6 == 2:
                    peer.sendall(b'\x40\x02'+data[start:start+2])
                    start += 2
                if name == b'valetudo/fixture/$state' and data[start:] == b'ready':
                    assert subscribed
                    command = len(topic).to_bytes(2,'big')+topic+b'START'
                    peer.sendall(bytes([0x30,len(command)])+command)
                    break
        else:
            raise AssertionError('missing ready announcement')
        for _ in range(40):
            attrs = json.loads(call(port,'/api/v2/robot/state/attributes'))
            if any(a.get('value') == 'cleaning' for a in attrs):
                status = json.loads(call(port,'/api/v2/mqtt/status'))
                assert status['stats']['messages']['count']['received'] >= 1
                assert status['state'] == 'ready'
                return
            time.sleep(0.1)
        raise AssertionError('command did not reach the simulator')


def run():
    with tempfile.TemporaryDirectory() as folder, socket.socket() as broker:
        broker.bind(('127.0.0.1',0))
        broker.listen()
        broker.settimeout(8)
        cfg = json.loads((ROOT/'backend/lib/res/default_config.json').read_text())
        cfg['embedded'] = False
        cfg['robot']['implementation'] = 'MockValetudoRobot'
        for name in ('updater','ntpClient','networkAdvertisement'):
            cfg[name]['enabled'] = False
        cfg['mqtt']['enabled'] = True
        cfg['mqtt']['connection'].update(host='127.0.0.1',port=broker.getsockname()[1])
        cfg['mqtt']['identity']['identifier'] = 'fixture'
        path = Path(folder)/'broker.json'
        path.write_text(json.dumps(cfg))
        with simulator(path) as port:
            peer,_ = broker.accept()
            with peer:
                peer.settimeout(8)
                serve(peer,port)


if __name__ == '__main__':
    run()
    print('Passed local broker discovery, command, state transition and HTTP statistics')
