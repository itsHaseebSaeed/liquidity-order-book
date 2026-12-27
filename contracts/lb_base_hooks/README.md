# Liquidity Book Base Hooks Contract

_Base contract for LBPair hooks_

A pair can tell another contract about every action, before and after it happens. This contract is a starting point for such a contract: it accepts all calls of its pair, refuses those of everybody else, and does nothing with them. Copy it and fill in the functions in [src/execute.rs](./src/execute.rs).

- The owner of the factory attaches it with `set_lb_hooks_parameters_on_pair`. The flags choose the calls.
- An error stops the whole action. A hooks contract with a mistake can therefore block a pair, including withdrawals, until the owner removes it with `remove_lb_hooks_on_pair`.
- During a "before" call, the pair refuses all messages, but it answers questions. During an "after" call, the action is complete and the pair accepts messages again.
