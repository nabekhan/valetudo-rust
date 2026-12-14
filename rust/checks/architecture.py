"""Validate the read-only ArchMe snapshot against the source and index port boundaries."""
import argparse
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
RUST = ROOT / 'rust'
baseline = json.loads((RUST/'research/archme.json').read_text())
nodes = baseline['nodes']
stories = [s for s in baseline['stories'] if s.get('sequence')]
links = {(a,b) for a,b,_ in baseline['links']}
files = [p for n in nodes.values() for p in n['files']]
assert (len(nodes),len(files),len(stories),len(links)) == (104,298,43,202)

assert all(a in nodes and b in nodes for a,b in links)
owners = {
    'ui':'browser', 'server':'app', 'server.drivers':'drivers',
    'server.drivers.mock':'robot', 'server.drivers.registry':'robot',
    'server.drivers.miio':'protocols', 'server.drivers.msmart':'protocols',
    'server.robot':'robot', 'server.mqtt':'mqtt',
    'server.network':'services', 'server.scheduler':'services',
    'server.updater':'services', 'server.runtime':'services',
    'server.runtime.logger':'app', 'server.http.routes':'robot',
    'server.http.alerts':'services', 'server.http.automation':'services',
    'server.http.connections':'services', 'server.http.system':'services',
}


def boundary(node):
    key = node.removeprefix('root.')
    if key.endswith('_map'):
        return 'protocols'
    while key:
        if key in owners:
            return owners[key]
        key = key.rpartition('.')[0]
    return 'external'


rows = ['# Architecture crosswalk', '',
        'Source snapshot from [ArchMe](https://www.archme.io/a/nabecite/valetudo/main-scan) at master 8f8ec1e.',
        'The target column assigns responsibility. A crate name does not certify implementation or equivalence.',
        'The sequence table preserves the original flow order, including conditional branches. Check runtime wiring separately.',
        '', '## Components', '', '| Original component | Target | Source anchors |', '|---|---|---|']
for name, node in nodes.items():
    anchors = ', '.join(f'[`{p}`](../../{p})' for p in node['files'])
    rows.append(f"| `{name}` | {boundary(name)} | {anchors} |")
rows.extend(['','## Flows','','| Story | Original boundary order |','|---|---|'])
unlinked=set()
for story in stories:
    edges=re.findall(r'([\w.]+)--?>>([\w.]+):',story['sequence'])
    assert edges
    order=[]
    for a,b in edges:
        assert a in nodes and b in nodes,(a,b)
        if (a,b) not in links and (b,a) not in links:
            unlinked.add((a,b))
        for name in (a,b):
            owner=boundary(name)
            if not order or owner!=order[-1]:
                order.append(owner)
    rows.append(f"| {story['title']} | {' → '.join(order)} |")
rows.extend(['','## Sequence edges without a corresponding diagram link',''])
rows.extend([f'- `{a}` → `{b}`' for a,b in sorted(unlinked)] or ['None.'])
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--check', action='store_true', help='Compare without writing the index')
parser.add_argument('--original', type=Path, help='Also audit an independent JavaScript source checkout')
args = parser.parse_args()
index = RUST / 'research/architecture.md'
rendered = '\n'.join(rows) + '\n'
if args.check:
    if index.read_text() != rendered:
        raise SystemExit('Architecture index differs from the ArchMe snapshot')
else:
    index.write_text(rendered)
print(f'ArchMe baseline: {len(nodes)} components, {len(files)} source anchors, {len(links)} directed links, {len(stories)} flows, {len(unlinked)} story-only pairs')


def validate_source_groups(original):
    assert all((original/f).exists() for f in files), 'Missing original source anchors'
    # An anchor can name a whole source tree. Check its contents too, including
    # the OpenAPI files that describe a different boundary from the JS handlers.
    sources = set()
    for relative in set(files):
        path = original / relative
        members = [path] if path.is_file() else [p for p in path.rglob('*') if p.is_file()]
        assert members, f'Empty source group {relative}'
        sources.update(members)
    for path in sources:
        if path.suffix == '.json':
            json.loads(path.read_text())
        else:
            assert path.read_text().strip(), f'Empty source file {path}'

    # Cross-check each model export against an anchored source file and the
    # profile used for model selection in the native runtime.
    profiles = json.loads((RUST / 'robot/src/profiles.json').read_text())
    exports = set()
    for family in ('roborock', 'viomi', 'dreame', 'midea', 'mock'):
        folder = original / 'backend/lib/robots' / family
        index = folder / 'index.js'
        assert index in sources, index
        members = re.findall(r'"(\w+ValetudoRobot)": require\("\./(\w+)"\)', index.read_text())
        assert members, family
        for name, module in members:
            assert name == module and (folder / f'{module}.js') in sources, name
            assert name not in exports, name
            exports.add(name)
    assert exports == {model['implementation'] for model in profiles['models']}
    exposed = {profiles['catalog'][index]['name'] for model in profiles['models']
               for mode in ('standalone', 'embedded') for index in model[mode]}

    # Compare the real Express type table with both the diagram's router
    # groups and the cases executed by robot/tests/dispatch.rs.
    dispatch = (original / 'backend/lib/webserver/CapabilitiesRouter.js').read_text()
    registrations = re.findall(r'\[capabilities\.(\w+)\.TYPE\]: capabilityRouters\.(\w+)', dispatch)
    cases = json.loads((RUST / 'robot/tests/dispatch.json').read_text())
    names = {name for name, _ in registrations}
    assert len(names) == len(registrations) == 52
    assert names == exposed == {case['name'] for case in cases}, 'Express and Rust dispatch cases diverge'
    routers = {Path(p).stem for key, node in nodes.items()
               if key.startswith('root.server.http.routes.') and not key.endswith('.dispatch')
               for p in node['files'] if p.endswith('Router.js')}
    assert routers == {router for _, router in registrations}, 'Unmapped capability router'
    print(f'{len(sources)} distinct source files, {len(exports)} models, {len(names)} capability registrations, '
          f'{len(routers)} router classes, {len(cases)} dispatch cases')


def validate_report():
    groups = [s for s in baseline['stories'] if 'subStoryIds' in s]
    flow_ids = [s['id'] for s in stories]
    assert [child for g in groups for child in g['subStoryIds']] == flow_ids
    participants = {}
    forward, replies = [], []
    for story in stories:
        messages = [line.strip() for line in story['sequence'].splitlines() if '>' in line]
        endpoints = set()
        for line in messages:
            edge = re.fullmatch(r'([\w.]+)(--?>>)([\w.]+): .+', line)
            assert edge, line
            a, arrow, b = edge.groups()
            if arrow == '->>':
                assert (a, b) in links, f'Forward message lacks directed link: {line}'
                forward.append((a, b))
            else:
                assert (a, b) in links or (b, a) in links, line
                replies.append((a, b))
            endpoints.update([a, b])
        participants[story['id']] = endpoints
    assert (len(forward), len(replies)) == (257, 71)
    diagram_only = links.difference(forward, replies)
    assert len(diagram_only) == 39

    report = (RUST / 'ARCHITECTURE.md').read_text()
    flows, components = [], []
    for line in report.splitlines():
        if not line.startswith('| `'):
            continue
        key, evidence, detail = [cell.strip() for cell in line.strip('|').split('|')]
        ids = re.findall(r'`([\w.]+)`', key)
        assert ids and detail, line
        if ids[0].startswith('root.'):
            components.extend(ids)
            related = re.findall(r'`(\w+)`', detail)
            for node in ids:
                assert any(p == node or p.startswith(node + '.')
                           for flow in related for p in participants[flow]), line
            paths = re.findall(r'`([^`]+)`', evidence)
            assert paths and all((RUST / p).exists() for p in paths), line
        else:
            flows.extend(ids)
            # Link directly to executable checks. The runner verifies behavior.
            paths = re.findall(r'\]\(([^)]+)\)', evidence)
            assert paths and all((RUST / p).is_file() for p in paths), line
    assert flows == flow_ids, 'Missing, duplicate or out-of-order flow in ARCHITECTURE.md'
    assert sorted(components) == sorted(nodes), 'Missing or duplicate component in ARCHITECTURE.md'
    print(f'{len(groups)} story groups, {len(forward)} forward messages, {len(replies)} replies, '
          f'{len(diagram_only)} diagram-only links, {len(components)} component references')


if args.original:
    validate_source_groups(args.original.resolve())
else:
    print('Source checkout skipped. Use --original to verify upstream anchors and exports.')
validate_report()
