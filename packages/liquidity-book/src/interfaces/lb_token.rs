//! The liquidity token that lives inside of each LB Pair.
//!
//! Every bin has its own fungible token, identified by the bin id. Balances and approvals are
//! private: reading them takes the viewing key of the account, or a permit that it signed.

use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Event, Uint256};

pub use secret_toolkit::permit::{Permit, TokenPermissions};

#[derive(thiserror::Error, Debug, PartialEq)]
pub enum LbTokenError {
    #[error("The LB pair cannot receive its own liquidity tokens!")]
    AddressThis,
    #[error("The number of ids and amounts must be equal, and not zero!")]
    InvalidLength,
    #[error("{0} cannot approve themselves!")]
    SelfApproval(Addr),
    #[error("Spender not approved! from: {from}, spender: {spender}")]
    SpenderNotApproved { from: Addr, spender: Addr },
    #[error("Transfer exceeds balance! from: {from}, id: {id}, amount: {amount}")]
    TransferExceedsBalance {
        from: Addr,
        id: u32,
        amount: Uint256,
    },
    #[error("Burn exceeds balance! account: {account}, id: {id}, amount: {amount}")]
    BurnExceedsBalance {
        account: Addr,
        id: u32,
        amount: Uint256,
    },
    #[error("Wrong viewing key for this address or viewing key not set")]
    Unauthorized,
    #[error("The permit does not allow this query!")]
    PermissionMissing,

    #[error(transparent)]
    StdError(#[from] cosmwasm_std::StdError),
}

/// These events tell who owns which liquidity, so only the sender of the transaction can read them.
pub trait LbTokenEventExt {
    fn transfer_batch(
        sender: &Addr,
        from: Option<&Addr>,
        to: Option<&Addr>,
        ids: &[u32],
        amounts: &[Uint256],
    ) -> Event {
        // Minted tokens come from nobody, and burned tokens go to nobody. The chain does not accept
        // empty attributes, so there is none for that side.
        Event::new("transfer_batch")
            .add_attribute("sender", sender)
            .add_attributes(from.map(|from| ("from", from)))
            .add_attributes(to.map(|to| ("to", to)))
            .add_attribute("ids", format!("{ids:?}"))
            .add_attribute(
                "amounts",
                format!(
                    "[{}]",
                    amounts
                        .iter()
                        .map(Uint256::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
    }

    fn approval_for_all(account: &Addr, spender: &Addr, approved: bool) -> Event {
        Event::new("approval_for_all")
            .add_attribute("account", account)
            .add_attribute("spender", spender)
            .add_attribute("approved", approved.to_string())
    }
}

impl LbTokenEventExt for Event {}

/// The queries that a permit can answer, about the account that signed it.
#[cw_serde]
pub enum QueryWithPermit {
    /// Needs the "balance" or the "owner" permission.
    BalanceOf { id: u32 },
    /// Needs the "balance" or the "owner" permission.
    BalanceOfBatch { ids: Vec<u32> },
    /// Needs the "balance" or the "owner" permission.
    UserBalances {
        page: Option<u32>,
        page_size: Option<u32>,
    },
    /// Needs the "allowance" or the "owner" permission.
    IsApprovedForAll { spender: String },
}

/// The data that `CreateViewingKey` returns.
#[cw_serde]
pub enum ExecuteAnswer {
    CreateViewingKey { key: String },
}

#[cw_serde]
pub struct LbTokenBalance {
    pub id: u32,
    pub balance: Uint256,
}

#[cw_serde]
pub struct UserBalancesResponse {
    /// In no particular order.
    pub balances: Vec<LbTokenBalance>,
    /// The number of bins in which the account has liquidity.
    pub total: u32,
}
