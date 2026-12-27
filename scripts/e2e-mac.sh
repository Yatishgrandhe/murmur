#!/bin/sh
# End-to-end check of Murmur on macOS through its built-in self-test (needs an unlocked screen).
#   scripts/e2e-mac.sh [--only NAME] [--binary PATH] [--paste] [--list]     (--help for the rest)
exec python3 "$(cd "$(dirname "$0")" && pwd)/e2e/harness.py" "$@"
