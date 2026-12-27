use liquidity_book::interfaces::lb_pair::ILbPair;
use secret_toolkit::storage::Item;

/// The only contract that can call the hooks.
pub static LB_PAIR: Item<ILbPair> = Item::new(b"lb_pair");
