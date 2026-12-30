use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Uint128};
use liquidity_book::interfaces::{lb_factory::ILbFactory, lb_pair::ILbPair};
use secret_toolkit::{serialization::Json, storage::Item};

pub static FACTORY_V2_2: Item<ILbFactory> = Item::new(b"factory_v2_2");

/// The viewing keys of the router are made from this.
pub static SECRET: Item<[u8; 32]> = Item::new(b"secret");

/// What the router does at the moment, while it waits for the answer of another contract. Empty
/// between two transactions.
pub static PENDING: Item<Pending, Json> = Item::new(b"pending");

#[cw_serde]
pub enum Pending {
    CreateLbPair,
    AddLiquidity(AddLiquidity),
    RemoveLiquidity(RemoveLiquidity),
    Swap(Swap),
}

#[cw_serde]
pub struct AddLiquidity {
    pub amount_x_min: Uint128,
    pub amount_y_min: Uint128,
    pub deposit_ids: Vec<u32>,
}

#[cw_serde]
pub struct RemoveLiquidity {
    pub amount_x_min: Uint128,
    pub amount_y_min: Uint128,
    /// The user has named the tokens in another order than the pair.
    pub is_wrong_order: bool,
}

#[cw_serde]
pub struct Swap {
    pub amount_in: Uint128,
    pub amount_out_min: Uint128,
    /// The swaps to do, the first one first.
    pub hops: Vec<Hop>,
    /// The swap whose result the router waits for.
    pub position: u32,
    /// Who gets the output of the last swap.
    pub to: Addr,
}

#[cw_serde]
pub struct Hop {
    pub pair: ILbPair,
    pub swap_for_y: bool,
}
