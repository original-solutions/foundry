#!/usr/bin/env python3
import json
import sys

given = json.load(sys.stdin)
event = given.get("event", {})

if event.get("event") == "build.pull_request":
    print("a pull request opened:", event["pull_request"], file=sys.stderr)
    badge = {"text": "PR opened", "tone": given["settings"]["tone"]}
    print(json.dumps({"badge": badge}))
