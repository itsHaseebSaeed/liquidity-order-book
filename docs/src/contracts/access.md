# Who Can Call What

Every message that changes something, and who is allowed to send it. Contracts have no `migrate` and no `sudo` entry point, so nobody can replace their code through them.

## LBPair

| Message | Who |
| --- | --- |
| `swap`, `mint`, `increase_oracle_length` | everybody |
| `burn`, `batch_transfer_from` | the owner of the shares, and spenders approved by them |
| `approve_for_all`, `create_viewing_key`, `set_viewing_key`, `revoke_permit` | everybody, for their own account |
| `collect_protocol_fees` | the fee recipient, who also gets the fees |
| `set_static_fee_parameters`, `set_hooks_parameters`, `force_decay`, `update_code_hashes` | the factory |
| `set_contract_status` | the owner of the factory |
| `finish_payout` | the pair itself |
| creating a pair | the factory |

`swap` and `mint` use the tokens that arrived since the last action. They have to be sent **in the same transaction**, as the router does. Otherwise the next caller gets them.

## LBFactory

| Message | Who |
| --- | --- |
| `create_lb_pair` | everybody if the preset is open, otherwise the owner |
| `accept_ownership` | the proposed new owner |
| everything else | the owner |

## LBRouter

| Message | Who |
| --- | --- |
| `create_lb_pair`, `add_liquidity`, `remove_liquidity`, `swap_exact_tokens_for_tokens`, `swap_tokens_for_exact_tokens` | everybody, with their own tokens |
| `register`, `register_batch` | everybody |
| `receive` | the contract of the first token of the swap |
| `sweep`, `sweep_lb_token` | the owner of the factory |

## LBBaseHooks

| Message | Who |
| --- | --- |
| everything | the linked pair |

The LBQuoter only answers questions.
