#!/bin/bash
# Building and packing are one step now.
exec "$(dirname "$0")/build-wasm.sh" "$@"
