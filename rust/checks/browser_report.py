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
    results = {}
    for file, lines, fixture in [
        ("components/ValetudoAppBar", [477, 502, 586, 609], "dom-desktop"),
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
