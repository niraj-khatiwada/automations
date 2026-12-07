#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

./scripts/build-clean-mic-driver.sh target
clang -O2 -Wall -Wextra -Werror \
    -framework CoreFoundation \
    -framework CoreAudio \
    -o target/test-clean-mic-driver \
    drivers/AutomationsCleanMic/test_driver.c

./target/test-clean-mic-driver "$PWD/target/AutomationsCleanMic.driver"
