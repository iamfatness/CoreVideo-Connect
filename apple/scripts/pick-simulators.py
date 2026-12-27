#!/usr/bin/env python3
"""Picks the simulators the CI `apple` job tests on: the first available iPhone and iPad of the
newest iOS runtime that has both.

Reads `xcrun simctl list devices available -j` on stdin; prints `iphone=<udid>`, `iphone_name=<name>`,
`ipad=<udid>`, `ipad_name=<name>` and `runtime=<id>` lines (for $GITHUB_OUTPUT). Exits 1 when no
runtime has both.
"""

import json
import re
import sys


def runtime_version(key):
    m = re.search(r"SimRuntime\.iOS-(\d+)-(\d+)(?:-(\d+))?$", key)
    if not m:
        return None
    return tuple(int(x) if x else 0 for x in m.groups())


def pick(devices):
    best = None
    for key, devs in devices.items():
        version = runtime_version(key)
        if version is None:
            continue
        ok = [d for d in devs if d.get("isAvailable", True)]
        iphone = next((d for d in ok if d.get("name", "").startswith("iPhone")), None)
        ipad = next((d for d in ok if d.get("name", "").startswith("iPad")), None)
        if iphone and ipad and (best is None or version > best[0]):
            best = (version, key, iphone, ipad)
    return best


def main():
    data = json.load(sys.stdin)
    best = pick(data.get("devices", {}))
    if best is None:
        print("no iOS runtime with both an iPhone and an iPad simulator", file=sys.stderr)
        return 1
    _, key, iphone, ipad = best
    print(f"runtime={key}")
    print(f"iphone={iphone['udid']}")
    print(f"iphone_name={iphone['name']}")
    print(f"ipad={ipad['udid']}")
    print(f"ipad_name={ipad['name']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
