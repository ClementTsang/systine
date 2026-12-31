#!/bin/sh

set -eu

BSD_TARGET="${1:-}"

if [ "$BSD_TARGET" = "x86_64-unknown-freebsd" ]; then
    pkg install -y curl
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs --output rustup.sh
    sh rustup.sh --default-toolchain stable -y
    . "$HOME/.cargo/env"
elif [ "$BSD_TARGET" = "x86_64-unknown-netbsd" ]; then
    /usr/sbin/pkg_add -u curl mozilla-rootcerts-openssl
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs --output rustup.sh
    sh rustup.sh --default-toolchain stable -y
    . "$HOME/.cargo/env"
elif [ "$BSD_TARGET" = "x86_64-unknown-openbsd" ]; then
    pkg_add -I rust
else
    echo "Unsupported BSD target: $BSD_TARGET"
    exit 1
fi

cargo test --no-fail-fast --locked -- --nocapture --quiet
