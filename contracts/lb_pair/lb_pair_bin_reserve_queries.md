# Reading the reserves of all bins

`GetAllBins` lists the bins that have liquidity, from low to high ids:

```rust
GetAllBins {
    /// Only bins above this one. Use the `last_id` of the previous answer to continue.
    id: Option<u32>,
    /// Skip this many pages, counted from 0.
    page: Option<u32>,
    /// 10 if left out, and at most 100.
    page_size: Option<u32>,
},
```

```rust
pub struct AllBinsResponse {
    pub reserves: Vec<BinResponse>,
    /// The last bin of this answer, or 0 if there are no more bins after it.
    pub last_id: u32,
    pub current_block_height: u64,
}

pub struct BinResponse {
    pub bin_id: u32,
    pub bin_reserve_x: Uint128,
    pub bin_reserve_y: Uint128,
}
```

1. Ask with a `page_size` and nothing else.
2. As long as `last_id` is not 0, ask again with `id: last_id`.

Prefer `id` to `page`: to skip pages, the contract has to walk over all of their bins, which costs more and more gas.

Bins can change between two questions. Compare `current_block_height` if all answers have to belong together.

## Keeping up with changes

The pair does not record when a bin changed. The events of the pair tell which bins an action touched, and `GetBins` reads just those:

| Event | Attributes with the ids |
| --- | --- |
| `swap` | `id`, one event for each bin |
| `deposited_to_bins`, `withdrawn_from_bins` | `ids` |
| `composition_fees` | `id` |

```rust
GetBins { ids: Vec<u32> },
```
