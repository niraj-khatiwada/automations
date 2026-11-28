#!/bin/sh
# Build and run the end-to-end scroll-speed harness.
#
# Requires Accessibility for the calling terminal. It posts a discrete wheel
# event and a continuous trackpad-like event, then verifies that only the wheel
# event was scaled.
set -eu
cd "$(dirname "$0")/.."

out="target/scroll-harness"
mkdir -p target
swiftc -O -swift-version 5 \
    swift/MouseBridge/MouseBridge.swift \
    swift/Tests/ScrollHarness/main.swift \
    -o "$out"
"$out"
