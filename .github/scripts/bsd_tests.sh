#!/bin/sh

set -eu

BSD_TARGET="${1:-}"

if [ "$BSD_TARGET" != "x86_64-unknown-openbsd" ]; then
    echo "Unsupported BSD target: $BSD_TARGET"
    exit 1
fi

pkg_add -I rust
cargo test --no-fail-fast --locked -- --nocapture --quiet
