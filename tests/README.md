# Contract Tests

These tests run the contracts of this repository on a simulated chain, together with real SNIP-20 tokens. The math library has its own tests in [`packages/liquidity-book`](../packages/liquidity-book).

```sh
make test                      # everything, in debug and in release mode
cargo test -p lb-tests         # only this folder
cargo test -p lb-tests -- router::
make random-test CASES=10000   # more random sequences
```

| File | What it tests |
| --- | --- |
| [exploits.rs](./src/exploits.rs) | One test for each bug that was found. All of them failed before the repairs |
| [pair.rs](./src/pair.rs), [factory.rs](./src/factory.rs), [router.rs](./src/router.rs), [quoter.rs](./src/quoter.rs), [hooks.rs](./src/hooks.rs) | Every message of each contract: success, wrong caller and bad input |
| [lp_token.rs](./src/lp_token.rs) | Shares: transfers, approvals, viewing keys and permits |
| [oracle.rs](./src/oracle.rs) | The price history, compared with a simple model |
| [sequences.rs](./src/sequences.rs) | Random actions of several users. After each step: does the pair hold enough tokens, do the shares add up, is every quote right, and did nobody make a profit from nothing? |
| [multitests/](./src/multitests) | The older integration tests, which used to run another copy of the contracts |

[harness.rs](./src/harness.rs) sets up the chain, and [attacker.rs](./src/attacker.rs) and [tokens.rs](./src/tokens.rs) have contracts that misbehave.

## When a random test fails

The older tests choose random amounts and print a line like `LB_TEST_SEED=123` when they fail. Set this variable to repeat the same run. The sequences print the shortest list of steps that fails. Turn it into an ordinary test before you repair the bug.

## What the simulated chain cannot show

- Gas. Large deposits or swaps through many bins could cost too much on the real chain.
- Encryption, and who can read which log.
- Replies that are nested in each other, exactly as the real chain orders them.

These need a run on [LocalSecret](https://github.com/scrtlabs/LocalSecret); see [lb_deployer](../script/lb_deployer/README.md).
