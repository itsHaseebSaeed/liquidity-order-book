#!/usr/bin/env bash
# Builds the contracts for the chain: ./code/<contract>.wasm.gz, ready to upload.
#
#   ./build-wasm.sh            build, check, optimize and compress
#   ./build-wasm.sh --check    build and check only; does not write to ./code
#
# Needs `wasm-opt` and `wasm-dis` (`brew install binaryen`, or `apt install binaryen`).
set -euo pipefail
cd "$(dirname "$0")"

CONTRACTS=(lb_base_hooks lb_factory lb_pair lb_quoter lb_router)

# The functions that `secret-cosmwasm-std` takes from the chain. The chain does not run a contract
# that needs any other.
CHAIN_FUNCTIONS="
    addr_canonicalize addr_humanize addr_validate
    check_gas gas_evaporate
    db_read db_remove db_write
    debug
    ed25519_batch_verify ed25519_sign ed25519_verify
    query_chain
    secp256k1_recover_pubkey secp256k1_sign secp256k1_verify
"

for tool in wasm-opt wasm-dis; do
    if ! command -v "$tool" > /dev/null; then
        echo "error: $tool not found. Please install binaryen." >&2
        exit 1
    fi
done

# One dependency is written in C. The `ar` of macOS throws away object files for wasm without an
# error, and the contract then asks the chain for the missing functions. The `ar` of the Rust
# toolchain works everywhere.
host="$(rustc -vV | sed -n 's/^host: //p')"
llvm_ar="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-ar"
if [ ! -x "$llvm_ar" ]; then
    echo "error: $llvm_ar not found. Please run: rustup component add llvm-tools" >&2
    exit 1
fi
export AR_wasm32_unknown_unknown="$llvm_ar"
# New versions of clang use instructions that a chain may not know, unless they are told not to.
export CFLAGS_wasm32_unknown_unknown="-mcpu=mvp"
# Error messages contain the paths of source files. Without the real folders, the contracts do not
# tell who built them, and builds in different places can be compared.
export CARGO_ENCODED_RUSTFLAGS
printf -v CARGO_ENCODED_RUSTFLAGS '%s\x1f' \
    "-Clink-arg=-s" \
    "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
    "--remap-path-prefix=$PWD=/src"
CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS%$'\x1f'}"

# a folder of its own, because the flags differ from those of the other builds
target="${CARGO_TARGET_DIR:-target}/wasm"
packages=()
for contract in "${CONTRACTS[@]}"; do
    packages+=(-p "${contract//_/-}")
done
cargo build --locked --lib --release \
    --target wasm32-unknown-unknown --target-dir "$target" "${packages[@]}"

built="$(mktemp -d)"
trap 'rm -r "$built"' EXIT

for contract in "${CONTRACTS[@]}"; do
    wasm="$built/$contract.wasm"
    wasm-opt -Oz --mvp-features --enable-sign-ext --enable-mutable-globals \
        "$target/wasm32-unknown-unknown/release/$contract.wasm" -o "$wasm"
    text="$(wasm-dis "$wasm")"

    imports="$(sed -nE 's/^ \(import "([^"]*)" "([^"]*)".*/\1.\2/p' <<< "$text")"
    if [ -z "$imports" ]; then
        echo "error: could not read the imports of $contract" >&2
        exit 1
    fi
    for import in $imports; do
        if ! grep -qwF -- "${import#env.}" <<< "$CHAIN_FUNCTIONS"; then
            echo "error: $contract needs $import, which the chain does not have" >&2
            exit 1
        fi
    done
    # nodes could disagree about the result of a calculation with floating point numbers
    if grep -qE '\bf(32|64)\.' <<< "$text"; then
        echo "error: $contract uses floating point numbers" >&2
        exit 1
    fi

    if grep -qaF -- "$HOME" "$wasm"; then
        echo "error: $contract contains the path of your home folder" >&2
        exit 1
    fi

    gzip -n -9 < "$wasm" > "$wasm.gz"
    echo "$contract: $(wc -c < "$wasm.gz" | tr -d ' ') bytes compressed"
done

if [ "${1:-}" = "--check" ]; then
    exit 0
fi

mkdir -p code/checksum
for contract in "${CONTRACTS[@]}"; do
    cp "$built/$contract.wasm.gz" "code/$contract.wasm.gz"
    # of the contract itself, not of the compressed file
    openssl dgst -sha256 -r "$built/$contract.wasm" | cut -d ' ' -f 1 \
        > "code/checksum/$contract.wasm.txt"
done
echo "The contracts are in ./code"
