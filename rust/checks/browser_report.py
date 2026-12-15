"""Collect fresh paired browser results after the documented serial suite."""

import argparse
import json
import os
from hashlib import sha256
from pathlib import Path

from parity import candidate, read
from parity_inventory import ROOT, discover

TARGET = ROOT / "rust/browser/target"
MARKER = TARGET / "browser-start.json"
MODELS = ("DreameD9ValetudoRobot", "ViomiV8ValetudoRobot")
VIEWS = ("desktop", "mobile")
ENGINES = ("chrome", "webkit")


def fresh(name):
    path = TARGET / (name + ".json")
    if path.stat().st_mtime_ns <= MARKER.stat().st_mtime_ns:
        raise ValueError("Stale browser observation " + name)
    return read(path)


def paired(name):
    pair = fresh(name)
    if not pair["original"] or pair["original"] != pair["rust"]:
        raise ValueError("Unmatched browser observation " + name)
    return pair


def route_results(inventory, pair):
    rows = {
        path: (resolved, title) for path, resolved, title in pair["original"]["rows"]
    }
    assert len(rows) == 37
    prefixes = {
        "AppRouter": "",
        "robot/RobotRouter": "/robot",
        "valetudo/ValetudoRouter": "/valetudo",
        "options/OptionsRouter": "/options",
        "options/ConnectivityOptionsRouter": "/options/connectivity",
        "options/RobotOptionsRouter": "/options/robot",
        "options/ValetudoOptionsRouter": "/options/valetudo",
        "options/MapManagementOptionsRouter": "/options/map_management",
    }
    for key, case in inventory.items():
        if not key.startswith("ui/") or not case["fixture"].startswith(
            ("Route.path ", "Navigate.to ")
        ):
            continue
        file, _ = case["reference"].split(":")
        prefix = prefixes[file.removeprefix("frontend/src/").removesuffix(".tsx")]
        # Multiple JSX attributes can occur on one line. Match the exact route
        # that caused each Navigate, including capability-dependent redirects.
        if case["fixture"].startswith("Navigate.to "):
            sibling = [
                item["fixture"]
                for k, item in inventory.items()
                if k.startswith("ui/")
                and item["reference"] == case["reference"]
                and item["fixture"].startswith("Route.path ")
            ]
            assert len(sibling) == 1
            descriptor = sibling[0]
        else:
            descriptor = case["fixture"]
        segment = json.loads(descriptor.split(" ", 1)[1].strip("{}"))
        if segment.endswith("/*"):
            base = prefix + "/" + segment[:-2]
            path = next(
                p
                for p, (dest, _) in rows.items()
                if p.startswith(base + "/") and dest == "#" + p
            )
        else:
            path = (
                prefix + "/" + ("unknown-route" if segment == "*" else segment)
            ).rstrip("/") or "/"
        dest, _ = rows[path]
        if case["fixture"].startswith("Navigate.to "):
            assert dest == "#" + json.loads(case["fixture"].split(" ", 1)[1])
        elif (
            segment != "*"
            and dest != "#" + path
            and segment not in ("camera", "spectator")
        ):
            # Conditional route was absent from the rendered route table.
            continue
        yield (
            key,
            {
                "status": "completed",
                "reference": case["reference"],
                "fixture": "navigation-desktop " + path,
                "command": "node tests/dom/compare.mjs desktop navigation",
                **{
                    side: next(row for row in pair[side]["rows"] if row[0] == path)
                    for side in ("original", "rust")
                },
            },
        )


def collect(inventory):
    pairs = {"markdown": paired("markdown"), "labels": paired("labels")}
    pairs["timer-card"] = paired("timer-card")
    steps = pairs["timer-card"]["rust"]
    assert [(action, choice, len(writes)) for action, choice, writes in steps] == [
        ("edit", "Cancel", 0),
        ("edit", "Save", 1),
        ("execute", "Escape", 0),
        ("execute", "No", 0),
        ("execute", "Yes", 1),
        ("delete", "Escape", 0),
        ("delete", "No", 0),
        ("delete", "Yes", 1),
    ]
    assert steps[4][2] == [["PUT", "/timers/aaa/action", {"action": "execute_now"}]]
    for engine in ENGINES:
        pairs[engine + "-wifi"] = paired(engine + "-wifi")
    for view in VIEWS:
        for scenario in ("navigation", "provision", "controls", "readonlyWifi"):
            name = scenario + "-" + view
            pairs[name] = paired(name)
        navigation = pairs["navigation-" + view]["rust"]
        assert (
            navigation["transition"] == ["connected", "not_connected"]
            and navigation["theme"] == '"dark"'
        )
        provision = pairs["provision-" + view]["rust"]
        assert (
            provision["scans"] == 2
            and provision["submitted"] == 1
            and provision["success"]
        )
        controls = pairs["controls-" + view]
        assert controls["tabKeptOpen"] == {"original": False, "rust": True}
        assert controls["rust"]["dismissed"] == ["x", "Escape", "panel"]
        assert controls["rust"]["confirmed"] == controls["rust"]["reloads"] == 1
        assert pairs["readonlyWifi-" + view]["rust"]["editable"] is False
        name = "dom-" + view
        pairs[name] = paired(name)
        sample = pairs[name]["rust"]
        assert sample["light"] != sample["dark"]
        assert sample["mapEvents"] == 2
        assert sample["authStates"] == [
            True,
            True,
            False,
            False,
            ["text", True, True],
            ["password", True, True],
        ]
        for engine in ENGINES:
            base = engine + "-" + view
            pairs[base] = paired(base)
            assert pairs[base]["rust"]["states"] == [
                "docked",
                "cleaning",
                "paused",
                "idle",
            ]
            for model in MODELS:
                key = base + "-" + model
                pairs[key] = paired(key)
                row = pairs[key]["rust"]
                assert row["opens"] == 2 and len(row["commands"]) == 1
                assert row["title"] == "Valetudo - Timers"

    video = paired("video-recovery")
    for side in ("original", "rust"):
        assert len(video[side]) == 384
        video[side] = sha256(bytes(video[side])).hexdigest()
    assert video["requests"] == 2 and video["writes"] == 0
    pairs["video-recovery"] = video
    diagnostics = {
        key: fresh(key)
        for key in ("cache", "reconnect", "directVideo", "consent", "polling")
    }
    cache = diagnostics["cache"]
    assert cache["elapsedMs"] >= 300000 and cache["writes"] == 0
    assert (cache["authReads"], cache["activeNetworkReads"]) == (2, 1)
    assert diagnostics["reconnect"]["connections"] == 3
    assert diagnostics["reconnect"]["writes"] == 0
    assert (
        diagnostics["polling"]["statistics"]
        == diagnostics["polling"]["maintenance"]
        == 2
    )
    assert (
        diagnostics["consent"]["streams"] == 0
        and diagnostics["directVideo"]["streams"] == 1
    )

    # Each entry references an action invoked in the named paired fixture.
    sites = {v["reference"]: k for k, v in inventory.items() if k.startswith("ui/")}
    results = dict(route_results(inventory, pairs["navigation-desktop"]))
    for file, lines, fixture in [
        ("RouterChoice", [29, 44], "navigation-desktop"),
        ("RouterChoice", [48], "dom-desktop"),
        (
            "ProvisioningPage",
            [112, 136, 173, 300, 316, 334, 337, 346, 358],
            "provision-mobile",
        ),
        ("components/ValetudoAppBar", [477, 502, 586, 609], "dom-desktop"),
        (
            "components/ValetudoAppBar",
            [418, 458, 491, 515, 521, 524, 534, 537, 546, 549, 558, 561, 644],
            "controls-desktop",
        ),
        ("components/ConfirmationDialog", [42, 48], "controls-mobile"),
        ("components/DetailPageHeaderRow", [76], "controls-mobile"),
        (
            "options/connectivity/WifiConnectivityPage",
            [227, 245, 248, 257, 305, 318, 321, 355, 379],
            "controls-mobile",
        ),
        ("options/connectivity/WifiConnectivityPage", [282], "readonlyWifi-desktop"),
        ("options/connectivity/AuthSettingsPage", [68, 103, 106], "dom-mobile"),
        ("valetudo/timers/TimerEditDialog", [227], "labels"),
        ("valetudo/timers/TimerEditDialog", [344, 352], "timer-card"),
        (
            "valetudo/timers/TimerCard",
            [200, 208, 216, 239, 251, 258, 273, 276, 286, 298, 305],
            "timer-card",
        ),
        ("controls/BasicControls", [132], "chrome-desktop"),
        ("valetudo/timers/Timers", [171], "webkit-mobile-" + MODELS[0]),
    ]:
        for line in lines:
            ref = f"frontend/src/{file}.tsx:{line}"
            results[sites[ref]] = {
                "status": "completed",
                "reference": ref,
                "fixture": fixture,
                "command": "python3 -B rust/checks/browser_report.py",
                **pairs[fixture],
            }
    return {
        "pairs": pairs,
        "results": results,
        "recoveryChecks": diagnostics,
        "scope": [
            "Both release frontends use the native simulator and disposable HTTP fixtures.",
            "D9 and V8 use standalone capability profiles with simulated state and streams.",
            "Map hashes compare Skia RGBA. Video hashes compare row 41 with JSMpeg after a 503.",
            "Markdown compares link, code, emphasis and disclosure semantics.",
            "TimerCard compares React and Wasm callbacks. The DOM harness supplies native dialog cancel behavior for Escape.",
            "Hash destinations, document titles and embedded Wi-Fi bypass use simulated network status. Hidden conditional routes stay open.",
            "Node UI probes unavailable camera and quirks. Rust bounds log reads and retries the short fixture. These request differences are asserted separately.",
            "Wi-Fi changes are intercepted. Tab closes the reference drawer but keeps Rust keyboard access. AppBar:421 remains open.",
            "Cache, consent, polling and standalone reconnect checks exercise Rust only.",
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--begin", action="store_true")
    args = parser.parse_args()
    inventory = discover(Path(os.environ["VALETUDO_ORIGINAL"]))
    current = candidate()
    if args.begin:
        TARGET.mkdir(exist_ok=True)
        MARKER.write_text(json.dumps(current))
        return
    start = read(MARKER)
    if (start["original"], start["tree"]) != (current["original"], current["tree"]):
        raise ValueError("Source changed during browser run")
    report = collect(inventory)
    if candidate() != current:
        raise ValueError("Source changed during collection")
    report.update(candidate=current, tested=start)
    (TARGET / "browser.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    )
    print(
        len(report["pairs"]), "paired observations,", len(report["results"]), "UI cases"
    )


if __name__ == "__main__":
    main()
