.PHONY: check
check:
	cargo clippy --workspace --all-targets -- -D warnings

.PHONY: clippy
clippy: check

.PHONY: format
format:
	cargo fmt --all

.PHONY: unit-test
unit-test:
	cargo test -p liquidity-book

# All tests, once with the debug settings and once with those of the chain. They are not the same:
# 256-bit numbers only notice an overflow in debug mode.
.PHONY: test
test:
	cargo test --workspace
	CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --workspace --release

# Random deposits, withdrawals, swaps and transfers. `make random-test CASES=10000` runs longer.
CASES ?= 1000
.PHONY: random-test
random-test:
	PROPTEST_CASES=$(CASES) CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
		cargo test -p lb-tests --release -- sequences::

# The contracts, ready to upload, in ./code
.PHONY: build build-mainnet
build build-mainnet:
	./build-wasm.sh

.PHONY: schema
schema:
	cargo schema
	cargo secretcli

# Run local development chain with four funded accounts (named a, b, c, and d)
.PHONY: start-server
start-server: # CTRL+C to stop
	docker run -it --rm -e FAST_BLOCKS=true \
		-p 1317:1317 -p 5000:5000 -p 9090:9090 -p 26657:26657 \
		--name localsecret ghcr.io/scrtlabs/localsecret:v1.25.0

# Upload the contracts to the local chain, set them up and write their addresses to a file. This
# relies on running `start-server` in another console.
.PHONY: deploy-local
deploy-local:
	cargo deploy

# Use the contracts in ./code on the local chain, from the first pair to the last withdrawal, and
# print the gas of every step. This relies on running `start-server` in another console.
.PHONY: test-local
test-local:
	cargo test-local
