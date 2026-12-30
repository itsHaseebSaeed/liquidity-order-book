# Building the contracts

```sh
make build
```

This runs [`build-wasm.sh`](./build-wasm.sh), which builds all contracts, makes them smaller, compresses them and puts them into `./code`. The SHA-256 of each contract, before compression, is in `./code/checksum`. It needs `wasm-opt` and `wasm-dis` from [binaryen](https://github.com/WebAssembly/binaryen).

Please do not upload what `cargo build` makes on its own. On macOS a part of one dependency is silently left out, and the chain cannot run the result. The script takes care of that, and stops if a contract

- needs a function that the chain does not have,
- uses wasm instructions that the chain may not know, or
- uses floating point numbers.

`./build-wasm.sh --check` does all of this without changing `./code`.

## Project aliases

Deploy contracts on-chain (see `lb-deployer` readme for more info). This uploads the files in `./code`, so build them first:

```sh
cargo deploy
```

Generate JSON schema definitions to `./schema`:

```sh
cargo schema
```

Generate example `secretcli` commands and responses to `./secretcli`:

```sh
cargo secretcli
```
