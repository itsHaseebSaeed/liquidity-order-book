//! The liquidity token of the pair. Every bin has its own token, with the id of the bin.

// Use this module's custom Error type
pub use liquidity_book::interfaces::lb_token::LbTokenError as Error;

/// Alias for Result<T, LbTokenError>
pub type Result<T, E = Error> = core::result::Result<T, E>;

use cosmwasm_std::{
    to_binary, Addr, Binary, Deps, DepsMut, Env, Event, MessageInfo, Response, StdError, StdResult,
    Storage, Uint256,
};
use liquidity_book::{core::pad_answer, interfaces::lb_token::*};
use secret_toolkit::{
    permit::{validate, RevokedPermits},
    serialization::Bincode2,
    storage::{Keymap, KeymapBuilder, WithoutIter},
    viewing_key::{ViewingKey, ViewingKeyStore},
};
use serde::Serialize;

const PREFIX_REVOKED_PERMITS: &str = "revoked_permits";

pub const DEFAULT_PAGE_SIZE: u32 = 10;
pub const MAX_PAGE_SIZE: u32 = 100;

/// The mapping from account to token id to account balance. The account is added as a suffix, which
/// makes one Keymap for each account. There are no entries for balances of zero, so this is also the
/// list of all bins in which an account has liquidity.
static BALANCES: Keymap<u32, Uint256> = Keymap::new(b"balances");

/// The mapping from token id to total supply.
static TOTAL_SUPPLIES: Keymap<u32, Uint256, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"total_supplies").without_iter().build();

/// Mapping from (account, spender) to approvals. There are only entries for approved spenders.
static SPENDER_APPROVALS: Keymap<(Addr, Addr), bool, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"spender_approvals")
        .without_iter()
        .build();

// ---- queries ----

/// Encodes the answer to a question that only the owner can ask.
pub fn private(answer: &impl Serialize) -> StdResult<Binary> {
    Ok(pad_answer(to_binary(answer)?, 256))
}

/// Returns the name of the token.
pub fn name() -> String {
    "Liquidity Book Token".to_string()
}

/// Returns the symbol of the token, usually a shorter version of the name.
pub fn symbol() -> String {
    "LBT".to_string()
}

/// Returns the total supply of token of type `id`.
pub fn total_supply(storage: &dyn Storage, id: u32) -> Uint256 {
    TOTAL_SUPPLIES.get(storage, &id).unwrap_or_default()
}

/// Returns the amount of tokens of type `id` owned by `account`.
pub fn balance_of(storage: &dyn Storage, account: &Addr, id: u32) -> Uint256 {
    BALANCES
        .add_suffix(account.as_bytes())
        .get(storage, &id)
        .unwrap_or_default()
}

/// Return the balances of multiple token types.
pub fn balance_of_batch(storage: &dyn Storage, account: &Addr, ids: &[u32]) -> Vec<Uint256> {
    ids.iter()
        .map(|id| balance_of(storage, account, *id))
        .collect()
}

/// Returns true if `spender` is approved to transfer `owner`'s tokens or if `spender` is the `owner`.
pub fn is_approved_for_all(storage: &dyn Storage, owner: &Addr, spender: &Addr) -> bool {
    owner == spender
        || SPENDER_APPROVALS
            .get(storage, &(owner.clone(), spender.clone()))
            .unwrap_or_default()
}

/// Returns all token types that the account owns, with their balances.
pub fn user_balances(
    storage: &dyn Storage,
    account: &Addr,
    page: Option<u32>,
    page_size: Option<u32>,
) -> StdResult<UserBalancesResponse> {
    let balances = BALANCES.add_suffix(account.as_bytes());
    let page_size = page_size.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
    // `usize` is as small as `u32` on the chain
    let skip = page.unwrap_or(0).saturating_mul(page_size) as usize;

    Ok(UserBalancesResponse {
        balances: balances
            .iter(storage)?
            .skip(skip)
            .take(page_size as usize)
            .map(|item| item.map(|(id, balance)| LbTokenBalance { id, balance }))
            .collect::<StdResult<_>>()?,
        total: balances.get_len(storage)?,
    })
}

/// Returns the address if the viewing key belongs to it.
pub fn authenticate(deps: Deps, account: &str, key: &str) -> Result<Addr> {
    let account = deps.api.addr_validate(account)?;
    ViewingKey::check(deps.storage, account.as_str(), key).map_err(|_| Error::Unauthorized)?;
    Ok(account)
}

/// Answers a question of the account that signed the permit.
pub fn query_with_permit(
    deps: Deps,
    env: &Env,
    permit: Permit,
    query: QueryWithPermit,
) -> Result<Binary> {
    let account = validate(
        deps,
        PREFIX_REVOKED_PERMITS,
        &permit,
        env.contract.address.to_string(),
        None,
    )?;
    let account = Addr::unchecked(account);

    let needed = match &query {
        QueryWithPermit::IsApprovedForAll { .. } => TokenPermissions::Allowance,
        QueryWithPermit::BalanceOf { .. }
        | QueryWithPermit::BalanceOfBatch { .. }
        | QueryWithPermit::UserBalances { .. } => TokenPermissions::Balance,
    };
    if !permit.check_permission(&needed) && !permit.check_permission(&TokenPermissions::Owner) {
        return Err(Error::PermissionMissing);
    }

    let answer = match query {
        QueryWithPermit::BalanceOf { id } => private(&balance_of(deps.storage, &account, id)),
        QueryWithPermit::BalanceOfBatch { ids } => {
            private(&balance_of_batch(deps.storage, &account, &ids))
        }
        QueryWithPermit::UserBalances { page, page_size } => {
            private(&user_balances(deps.storage, &account, page, page_size)?)
        }
        QueryWithPermit::IsApprovedForAll { spender } => {
            let spender = deps.api.addr_validate(&spender)?;
            private(&is_approved_for_all(deps.storage, &account, &spender))
        }
    }?;

    Ok(answer)
}

// ---- messages ----

/// Grants or revokes permission to `spender` to transfer or burn the caller's tokens, according to `approved`.
pub fn approve_for_all(
    deps: DepsMut,
    info: MessageInfo,
    spender: String,
    approved: bool,
) -> Result<Response> {
    let owner = info.sender;
    let spender = deps.api.addr_validate(&spender)?;

    if owner == spender {
        return Err(Error::SelfApproval(owner));
    }

    let key = (owner.clone(), spender.clone());
    if approved {
        SPENDER_APPROVALS.insert(deps.storage, &key, &true)?;
    } else if SPENDER_APPROVALS.contains(deps.storage, &key) {
        SPENDER_APPROVALS.remove(deps.storage, &key)?;
    }

    Ok(Response::new().add_event(Event::approval_for_all(&owner, &spender, approved)))
}

/// Batch transfers `amounts` of `ids` from `from` to `to`.
///
/// The caller has checked that the sender is approved and that the recipient is not the pair.
pub fn batch_transfer(
    storage: &mut dyn Storage,
    from: &Addr,
    to: &Addr,
    ids: &[u32],
    amounts: &[Uint256],
) -> Result<()> {
    check_length(ids, amounts)?;

    for (id, amount) in ids.iter().zip(amounts) {
        if !take(storage, from, *id, *amount)? {
            return Err(Error::TransferExceedsBalance {
                from: from.clone(),
                id: *id,
                amount: *amount,
            });
        }
        give(storage, to, *id, *amount)?;
    }

    Ok(())
}

/// Sets the first random numbers for `create_viewing_key`.
pub fn set_viewing_key_seed(storage: &mut dyn Storage, seed: &[u8]) {
    ViewingKey::set_seed(storage, seed);
}

/// Creates a new viewing key for the sender, and returns it.
pub fn create_viewing_key(
    deps: DepsMut,
    env: &Env,
    info: &MessageInfo,
    entropy: String,
) -> Result<Response> {
    let key = ViewingKey::create(
        deps.storage,
        info,
        env,
        info.sender.as_str(),
        entropy.as_bytes(),
    );

    Ok(Response::new().set_data(to_binary(&ExecuteAnswer::CreateViewingKey { key })?))
}

/// Uses a viewing key that the sender chose.
pub fn set_viewing_key(deps: DepsMut, info: &MessageInfo, key: &str) -> Response {
    ViewingKey::set(deps.storage, info.sender.as_str(), key);
    Response::new()
}

/// Makes a permit of the sender useless from now on.
pub fn revoke_permit(deps: DepsMut, info: &MessageInfo, permit_name: &str) -> Response {
    RevokedPermits::revoke_permit(
        deps.storage,
        PREFIX_REVOKED_PERMITS,
        info.sender.as_str(),
        permit_name,
    );
    Response::new()
}

// ---- for the pair ----

/// Check if the spender is approved for all.
pub fn check_approval(storage: &dyn Storage, from: &Addr, spender: &Addr) -> Result<()> {
    if !is_approved_for_all(storage, from, spender) {
        return Err(Error::SpenderNotApproved {
            from: from.clone(),
            spender: spender.clone(),
        });
    }
    Ok(())
}

/// Check if there is one amount for each id, and at least one.
pub fn check_length(ids: &[u32], amounts: &[Uint256]) -> Result<()> {
    if ids.is_empty() || ids.len() != amounts.len() {
        return Err(Error::InvalidLength);
    }
    Ok(())
}

/// Mint `amount` of `id` to `account`.
/// The event should be emitted by the caller.
pub fn mint(storage: &mut dyn Storage, account: &Addr, id: u32, amount: Uint256) -> Result<()> {
    let supply = total_supply(storage, id)
        .checked_add(amount)
        .map_err(StdError::from)?;
    TOTAL_SUPPLIES.insert(storage, &id, &supply)?;

    give(storage, account, id, amount)
}

/// Burn `amount` of `id` from `account`.
/// The event should be emitted by the caller.
pub fn burn(storage: &mut dyn Storage, account: &Addr, id: u32, amount: Uint256) -> Result<()> {
    if !take(storage, account, id, amount)? {
        return Err(Error::BurnExceedsBalance {
            account: account.clone(),
            id,
            amount,
        });
    }

    let supply = total_supply(storage, id)
        .checked_sub(amount)
        .map_err(StdError::from)?;
    if supply.is_zero() {
        TOTAL_SUPPLIES.remove(storage, &id)?;
    } else {
        TOTAL_SUPPLIES.insert(storage, &id, &supply)?;
    }

    Ok(())
}

/// Adds to a balance.
fn give(storage: &mut dyn Storage, account: &Addr, id: u32, amount: Uint256) -> Result<()> {
    if amount.is_zero() {
        return Ok(());
    }

    let balances = BALANCES.add_suffix(account.as_bytes());
    // no overflow: the total supply fits, and no balance is higher than that
    let balance = balances
        .get(storage, &id)
        .unwrap_or_default()
        .checked_add(amount)
        .map_err(StdError::from)?;
    balances.insert(storage, &id, &balance)?;

    Ok(())
}

/// Takes from a balance. Returns false if it is too low.
fn take(storage: &mut dyn Storage, account: &Addr, id: u32, amount: Uint256) -> Result<bool> {
    let balances = BALANCES.add_suffix(account.as_bytes());
    let balance = balances.get(storage, &id).unwrap_or_default();

    if balance < amount {
        return Ok(false);
    }
    if balance == amount {
        if !balance.is_zero() {
            balances.remove(storage, &id)?;
        }
    } else {
        balances.insert(storage, &id, &(balance - amount))?;
    }
    Ok(true)
}
