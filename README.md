# Liquidity Book

A port of [Joe-V2: Liquidity Book](https://github.com/traderjoe-xyz/joe-v2) to CosmWasm, for [Secret Network](https://scrt.network). It follows the original as closely as the chain allows; the [differences](./docs/src/key_changes.md) are listed in the docs.

> **This code has not been audited.** The tests are thorough, but they cannot replace an outside review. Start on a testnet, and use low limits before you trust it with real money.

- The [LBPair](./contracts/lb_pair) contains all the logic of a pair: swaps, deposits, withdrawals and fees. It also keeps the shares of the liquidity providers, one token for each bin. Pairs are always created by the factory.
- The [LBFactory](./contracts/lb_factory) creates the pairs and is the registry of all pairs. Its owner sets the fee presets, the fee recipient, the hooks and the pair implementation, and can pause pairs. Everybody can create pairs from an open preset; only the owner can use the others.
- The [LBRouter](./contracts/lb_router) is the contract that users talk to. It adds the checks that a pair does not make: minimum amounts, deadlines and refunds. Do not send tokens to a pair directly.
- The [LBQuoter](./contracts/lb_quoter) finds the best pairs for a swap along a given route of tokens. Ask it before a swap.
- The [LBBaseHooks](./contracts/lb_base_hooks) is a starting point for contracts that want to be told about every action in a pair.

```mermaid
flowchart LR
      E((Token X))-->A;
      F((Token Y))-->A;
      A{LBRouter}-->|creates pairs| B(LBFactory);
      A-->|swaps, deposits, withdraws| C;
      B-->|creates and manages| C(LBPair);
      C-->|tells about every action| D(Hooks, optional);
      G{LBQuoter}-->|asks for prices| C;
      style A stroke:#649,stroke-width:2px;
      style B stroke:#649,stroke-width:2px;
      style C stroke:#67d,stroke-width:2px;
      style D stroke:#67d,stroke-width:1px;
      style E stroke:#ce8,stroke-width:1px;
      style F stroke:#ce8,stroke-width:1px;
      style G stroke:#649,stroke-width:2px;
```

## Working with the code

[rustup](https://rustup.rs) installs the right compiler on the first `cargo` command. Building the contracts also needs [binaryen](https://github.com/WebAssembly/binaryen) (`brew install binaryen`).

| Command            | What it does                                                               |
| ------------------ | -------------------------------------------------------------------------- |
| `make test`        | Runs all tests, once in debug and once in release mode                     |
| `make random-test` | Runs random actions of several users and checks that no money is missing  |
| `make check`       | Runs the linter                                                            |
| `make build`       | Builds the contracts into `./code`, ready to upload                        |
| `make schema`      | Updates the [JSON schemas](./schema) and the [example commands](./secretcli) |

More about the tests is in [tests/README.md](./tests/README.md), more about building in [building.md](./building.md).
