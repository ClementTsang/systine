#!/bin/sh

set -eu

target="${1:-}"

case "$target" in
    x86_64-pc-solaris | x86_64-unknown-illumos)
        ;;
    *)
        echo "Unsupported VM test target: $target" >&2
        exit 1
        ;;
esac

test_dir="target/$target/debug"
if [ ! -d "$test_dir" ]; then
    echo "Test binary directory does not exist: $test_dir" >&2
    exit 1
fi

test_binaries=$(find "$test_dir" -type f -name 'systine-*' -exec sh -c '
    if [ -x "$1" ]; then
        printf "%s\n" "$1"
    fi
' sh {} \;)
if [ -z "$test_binaries" ]; then
    echo "No executable test binaries found under $test_dir" >&2
    exit 1
fi

printf '%s\n' "$test_binaries" | while IFS= read -r test_binary; do
    "$test_binary" --nocapture --quiet
done
