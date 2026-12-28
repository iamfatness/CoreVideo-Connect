#!/usr/bin/env python3
"""Prints the scheme that tests every target of a Swift package: reads `xcodebuild -list -json`
(run in the package directory) on stdin; the `<Package>-Package` scheme Xcode makes for a package
with several products, else the first scheme."""

import json
import sys

data = json.load(sys.stdin)
schemes = (data.get("workspace") or data.get("project") or {}).get("schemes", [])
if not schemes:
    print("no schemes", file=sys.stderr)
    sys.exit(1)
print(next((s for s in schemes if s.endswith("-Package")), schemes[0]))
