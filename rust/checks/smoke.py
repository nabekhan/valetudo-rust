"""Exercise real sockets and persisted settings without touching a robot."""
from contextlib import contextmanager
import base64
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / 'rust/app/target/debug/valetudo'
AUTH = '/api/v2/valetudo/config/interfaces/http/auth/basic'
CREDS = {'Authorization': 'Basic ' + base64.b64encode(b'operator:only-a-test').decode()}


@contextmanager
def simulator(config, *, binary=BINARY, guard=None, stdout=None):
    command = [guard, binary] if guard else [binary]
    with subprocess.Popen(command, stdout=stdout, stderr=subprocess.PIPE, text=True, env={
        **os.environ, 'VALETUDO_CONFIG_PATH': str(config), 'PORT': '0',
    }) as proc:
        try:
            first = proc.stderr.readline()
            port = re.search(r'127\.0\.0\.1:(\d+)', first)
            assert port, first
            yield int(port[1])
        finally:
            proc.terminate()
            try:
                code = proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            assert code == 0, proc.stderr.read()


def call(port, path, status=200, body=None, headers=None):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
    try:
        conn.request('GET' if body is None else 'PUT', path,
                     None if body is None else json.dumps(body),
                     {'Content-Type': 'application/json', **(headers or {})})
        reply = conn.getresponse()
        data = reply.read()
        assert reply.status == status, (path, reply.status, data[:180])
        assert reply.getheader('X-Valetudo-Version')
        return data
    finally:
        conn.close()


def check_commands(port):
    commands = json.loads((ROOT/'rust/robot/tests/commands.json').read_text())
    for step in commands:
        path = '/api/v2/robot' + step['url']
        call(port, path, status=step['status'], body=step['body'])
        if 'read' in step:
            cap = '/'.join(path.split('/')[:6])
            assert json.loads(call(port, cap)) == step['read'], cap
        if 'attributes' in step:
            attrs = json.loads(call(port, '/api/v2/robot/state/attributes'))
            values = [a.get('value', a.get('level')) for a in attrs[7:]]
            assert values == step['attributes'], (path, values, step['attributes'])
    print(f"Passed {len(commands)} original simulator writes and associated readbacks over HTTP")


def run(folder, *, binary=BINARY):
    path = folder / 'mock.json'
    original = (ROOT/'backend/lib/res/default_config.json').read_bytes()
    path.write_bytes(original)
    refused = subprocess.run([binary], env={**os.environ, 'PORT': '0',
        'VALETUDO_CONFIG_PATH':str(path)}, capture_output=True, timeout=5)
    assert refused.returncode and b'physical' in refused.stderr and path.read_bytes() == original
    config = json.loads(original)
    config['embedded'] = False
    config['robot']['implementation'] = 'MockValetudoRobot'
    for name in ('updater','mqtt','ntpClient','networkAdvertisement'):
        config[name]['enabled'] = False
    path.write_text(json.dumps(config))
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        assets = Path(tmp)
        (assets / 'index.html').write_text('<html>public</html>')
        private = assets / 'private.json'
        private.write_bytes(path.read_bytes())
        refused = subprocess.run([binary], env={**os.environ, 'PORT': '0',
            'VALETUDO_CONFIG_PATH': str(private), 'VALETUDO_ASSETS': tmp},
            capture_output=True, timeout=5)
        assert refused.returncode and b'outside the browser asset' in refused.stderr
        assert private.read_bytes() == path.read_bytes()
        private.unlink()
        (assets / 'link.json').symlink_to(path)
        (assets / 'nested').mkdir()
        (assets / 'nested/index.html').symlink_to(path)
        with patch.dict(os.environ, VALETUDO_ASSETS=tmp), simulator(path, binary=binary) as port:
            assert call(port, '/') == b'<html>public</html>'
            for url in ('/link.json', '/nested/', '/nested/index.html'):
                call(port, url, 404)
    with simulator(path, binary=binary) as port:
        assert b'<html' in call(port, '/').lower()
        assert b'<presentationURL>http://127.0.0.1</presentationURL>' in call(port, '/_ssdp/valetudo.xml')
        assert b'HTTP simulator ready' in call(port,'/api/v2/valetudo/log/content')
        assert json.loads(call(port, '/api/v2/robot/state/map'))['layers']
        check_commands(port)
        call(port, AUTH, body={'enabled':True, 'username':'operator', 'password':'only-a-test'})
        call(port, '/', 401)
        call(port, '/api/v2/robot', 401)
        call(port, '/api/v2/robot/state/sse', 401)
        assert json.loads(call(port, AUTH, headers=CREDS))['password'] == ''
    with simulator(path, binary=binary) as port:
        call(port, '/api/v2/robot', 401)
        stream = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
        stream.request('GET','/api/v2/robot/state/attributes/sse', headers=CREDS)
        response = stream.getresponse()
        assert response.status == 200 and response.getheader('Content-Type') == 'text/event-stream; charset=utf-8'
        call(port, '/api/v2/robot/capabilities/BasicControlCapability',
             body={'action':'start'}, headers=CREDS)
        assert response.readline().strip() == b'event: StateAttributesUpdated'
        attrs = json.loads(response.readline().split(b':',1)[1])
        assert any(a.get('value')=='cleaning' for a in attrs), attrs
    assert not response.read().strip()
    stream.close()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as folder:
        run(Path(folder))
    print('Passed refusal, browser, discovery, logs, map, auth, persistence, SSE and shutdown')
