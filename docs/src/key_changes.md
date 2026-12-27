# Key Changes

This page lists where the contracts differ from [Joe-V2](https://github.com/traderjoe-xyz/joe-v2) (version 2.2). Everything that is not mentioned here should behave like the original.

## Left out

- **Flash loans.** Nothing else depends on them, and they are risky.
- **Native coins.** All contracts refuse them. Users wrap SCRT into sSCRT first.
- **Older pairs (V1, V2.0, V2.1) and tokens that take a fee on every transfer.** The router has no paths for them.

## Privacy

- LP balances and approvals can only be read with a viewing key or a permit of the owner. The total supply of each bin is public.
- Events show the amounts, bins and fees of an action to everybody, but the addresses of users only to the sender of the transaction. The chain itself shows who signed a transaction, so **deposits, withdrawals and swaps are not private**. Transfers of LP tokens are, except for the length of the encrypted message.
- A pair and the router look up their own token balances with viewing keys that nobody knows, one for each token.

## The pair

- The LP token is a part of the pair. There is no separate contract for it.
- The pair keeps the order of the two tokens in which it was created. Any order finds it in the factory.
- There is a pause switch with three positions: `Active`, `LpWithdrawOnly` and `FreezeAll`. The owner of the factory decides.
- The pair refuses every other message while a "before" hook runs, and between two payments of one action. During an "after" hook the action is complete, so the hooks contract can use the pair again; the original does not allow that.
- Payments are made with `Transfer`, so the recipient is not called.
- Between two payments the pair is locked. It opens again with a message to itself, `FinishPayout`, and not with a reply to the second payment: old token contracts (CosmWasm 0.10) lose the way back to the router when they are asked for a reply. A hooks contract does get asked for one, so it has to be a newer contract (CosmWasm 1.0).
- Hooks can fail an action, but they cannot change it. There are no hooks for flash loans.
- The history of the oracle starts when somebody switches it on. Earlier times are "too old"; the original answers for them with the price of the first swap that it sees.
- On Secret Network, every message carries the code hash of its target. When the admin of a token replaces its code, a pair cannot use the token, and nobody can withdraw it, until the owner of the factory sends the new code hash with `UpdateCodeHashesOnPair`. The address of a token never changes, and the pair refuses a hash that does not work.
- The first deposit in a bin gets shares of the size of the square root of its liquidity, as in version 2.2.

## The factory

- `TransferOwnership` only proposes a new owner, who then has to accept.
- It has a pause switch of its own, which only stops new pairs.
- An ignored pair is left out of the suggestions of the quoter. As in the original, a path that names it still works. To stop a pair, pause it.
- The label of a new pair ends with a random number. The chain uses a label only once, so somebody could block a pair by taking its label first.

## The router

- A swap can be paid in two ways: with an allowance, or by sending the tokens to the router with the swap message inside (`Send` of SNIP-20).
- Tokens that are not needed go back to the owner.
- A swap for an exact output gives at least the wanted amount. It gives one unit more if no input buys the amount exactly.
- `Register` tells a token about the router. Anybody can call it, once for each new token, before the first payment with `Send`.
