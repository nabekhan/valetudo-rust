"""Generate an operator-verifiable native release index for this build only."""
from hashlib import file_digest
from pathlib import Path
import json
import os
import sys
import tempfile
import tomllib

folder = Path('/build/dist')
version = tomllib.loads(Path('rust/app/Cargo.toml').read_text())['package']['version']
checksums = {}
for variant in sys.argv[1:]:
    for prefix in ('valetudo-', 'valetudo-guard-'):
        name = prefix + variant
        with (folder/name).open('rb') as package:
            checksums[name] = file_digest(package, 'sha256').hexdigest()
with tempfile.NamedTemporaryFile(dir=folder, mode='w', delete=False) as output:
    json.dump(dict(version=version, sha256sums=checksums), output, indent=2, sort_keys=True)
    output.write('\n')
    output.flush()
    os.fsync(output.fileno())
os.replace(output.name, folder/'valetudo-release.json')
