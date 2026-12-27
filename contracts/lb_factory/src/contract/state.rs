use cosmwasm_schema::cw_serde;
use cosmwasm_std::Addr;
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_factory::{ContractStatus, Implementation, LbPairInformation},
        lb_pair::LbPair,
    },
    libraries::PairParameters,
};
use secret_toolkit::{
    serialization::{Bincode2, Json},
    storage::{AppendStore, Item, Keymap, KeymapBuilder, Keyset, WithoutIter},
};
use std::collections::BTreeSet;

pub static OWNER: Item<Addr> = Item::new(b"owner");
/// Who can accept the ownership. Empty most of the time.
pub static PENDING_OWNER: Item<Addr> = Item::new(b"pending_owner");
pub static CONTRACT_STATUS: Item<ContractStatus, Json> = Item::new(b"contract_status");

pub static FEE_RECIPIENT: Item<Addr> = Item::new(b"fee_recipient");
pub static LB_PAIR_IMPLEMENTATION: Item<Implementation> = Item::new(b"lb_pair_implementation");

// NOTE: These collections remember their length after the first use. A new one is made for every
// message, so that nothing is remembered from one message to the next. On chain that never happens,
// but in tests all messages share the same memory.

pub fn all_lb_pairs() -> AppendStore<'static, LbPair, Json> {
    AppendStore::new(b"all_lb_pairs")
}

/// The bin steps that have a preset.
pub fn preset_bin_steps() -> Keyset<'static, u16> {
    Keyset::new(b"preset_bin_steps")
}

/// Mapping from the address of a token to that token, for all tokens that can be the token Y.
pub fn quote_asset_whitelist() -> Keymap<'static, String, TokenType, Json> {
    Keymap::new(b"quote_asset_whitelist")
}

/// Mapping from a (tokenA, tokenB, binStep) to a LBPair. The tokens are ordered to save gas, but they can be
/// in the reverse order in the actual pair.
/// Always query one of the 2 tokens of the pair to assert the order of the 2 tokens.
pub static LB_PAIRS_INFO: Keymap<(String, String, u16), LbPairInformation, Json, WithoutIter> =
    KeymapBuilder::new(b"lb_pairs_info").without_iter().build();

pub static PRESETS: Keymap<u16, PairParameters, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"presets").without_iter().build();

/// Mapping from a (tokenA, tokenB) to a set of available bin steps, this is used to keep track of the
/// bin steps that are already used for a pair.
/// The tokens are ordered to save gas, but they can be in the reverse order in the actual pair.
/// Always query one of the 2 tokens of the pair to assert the order of the 2 tokens.
pub static AVAILABLE_LB_PAIR_BIN_STEPS: Keymap<(String, String), BTreeSet<u16>, Json, WithoutIter> =
    KeymapBuilder::new(b"available_lb_pair_bin_steps")
        .without_iter()
        .build();

/// The pair that is being created, while the factory waits for its address.
pub static EPHEMERAL_LB_PAIR: Item<EphemeralLbPair, Json> = Item::new(b"ephemeral_lb_pair");

#[cw_serde]
pub struct EphemeralLbPair {
    pub token_x: TokenType,
    pub token_y: TokenType,
    pub bin_step: u16,
    pub code_hash: String,
    pub created_by_owner: bool,
}
