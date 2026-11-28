#!/bin/sh
# Build and run the end-to-end mouse engine harness.
#
# Requires Accessibility + Input Monitoring for the calling terminal. The test
# opens a small text window, sends itself a middle click, and checks that the
# engine swallowed it and typed Return.
set -eu
cd "$(dirname "$0")/.."

out="target/mouse-harness"
mkdir -p target
swiftc -O -swift-version 5 \
    swift/MouseBridge/MouseBridge.swift \
    swift/Tests/MouseHarness/main.swift \
    -o "$out"
"$out"
