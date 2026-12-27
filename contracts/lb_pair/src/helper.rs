use crate::{state::*, Error, Result};
use cosmwasm_std::{Addr, Deps, Env, Response, Storage};
use liquidity_book::{
    core::TokenType,
    interfaces::lb_pair::{ExecuteMsg, ILbPair},
    libraries::{constants::MAX_FEE, Bytes32, PackedUint128Math, PairParameters},
};
use secret_toolkit::{crypto::ContractPrng, serialization::Json, storage::Item};

/// The tokens that are in the pair right now, as reported by the token contracts.
pub fn query_balances(deps: Deps, env: &Env) -> Result<(u128, u128)> {
    Ok((
        query_balance(deps, env, &TOKEN_X, &VIEWING_KEY_X)?,
        query_balance(deps, env, &TOKEN_Y, &VIEWING_KEY_Y)?,
    ))
}

pub fn query_balance(
    deps: Deps,
    env: &Env,
    token: &Item<TokenType, Json>,
    viewing_key: &Item<String>,
) -> Result<u128> {
    let balance = token.load(deps.storage)?.query_balance(
        deps,
        env.contract.address.to_string(),
        viewing_key.load(deps.storage)?,
    )?;
    Ok(balance.u128())
}

/// Transfers the encoded amounts to the recipient for both tokens, after the messages that are already
/// in the response.
///
/// Two payments lock the pair. It ends the lock with a message to itself. A reply to the second
/// payment would be simpler, but old token contracts break the replies of the contracts that called
/// the pair.
///
/// # Arguments
///
/// * `amounts` - The amounts, encoded as follows:
///     * [0 - 128[: amount_x
///     * [128 - 256[: amount_y
/// * `recipient` - The recipient
pub fn pay_out(
    storage: &mut dyn Storage,
    env: &Env,
    response: Response,
    amounts: Bytes32,
    recipient: &Addr,
) -> Result<Response> {
    let (amount_x, amount_y) = amounts.decode();

    let pay_x = TOKEN_X
        .load(storage)?
        .transfer(amount_x.into(), recipient)?;
    let pay_y = TOKEN_Y
        .load(storage)?
        .transfer(amount_y.into(), recipient)?;

    let (Some(pay_x), Some(pay_y)) = (&pay_x, &pay_y) else {
        return Ok(response.add_messages(pay_x).add_messages(pay_y));
    };

    PENDING.save(storage, &Pending::Payout)?;

    Ok(response
        .add_message(pay_x.clone())
        .add_message(pay_y.clone())
        .add_message(ILbPair(env.contract.clone()).execute(&ExecuteMsg::FinishPayout {})?))
}

/// Returns id of the next non-empty bin.
///
/// # Arguments
/// * `swap_for_y` - Whether the swap is for Y
/// * `id` - The id of the bin
pub fn next_non_empty_bin(storage: &dyn Storage, swap_for_y: bool, id: u32) -> u32 {
    if swap_for_y {
        TREE.find_first_right(storage, id)
    } else {
        TREE.find_first_left(storage, id)
    }
}

/// Checks that these static fee parameters are allowed: they cannot all be zero, and the fee cannot
/// be more than 10% even if the volatility is at its maximum.
pub fn validate_fee_parameters(parameters: &PairParameters, bin_step: u16) -> Result<()> {
    if !parameters.has_static_fee_parameters() {
        return Err(Error::InvalidStaticFeeParameters);
    }
    if parameters.get_max_total_fee(bin_step)? > MAX_FEE {
        return Err(Error::MaxTotalFeeExceeded);
    }
    Ok(())
}

pub fn only_factory(deps: Deps, sender: &Addr) -> Result<()> {
    if FACTORY.load(deps.storage)?.address != *sender {
        return Err(Error::OnlyFactory);
    }
    Ok(())
}

pub fn only_factory_owner(deps: Deps, sender: &Addr) -> Result<()> {
    if FACTORY.load(deps.storage)?.get_owner(deps.querier)? != *sender {
        return Err(Error::OnlyFactoryOwner);
    }
    Ok(())
}

/// Checks that the recipient of tokens is a valid address, and not the pair itself. The pair would
/// see those tokens as a payment by whoever calls it next.
pub fn validate_recipient(deps: Deps, env: &Env, recipient: &str) -> Result<Addr> {
    let recipient = deps.api.addr_validate(recipient)?;
    if recipient == env.contract.address {
        return Err(Error::InvalidRecipient);
    }
    Ok(recipient)
}

/// 32 bytes that nobody else can know, and that depend on `purpose`.
///
/// The chain derives the random number of a block separately for each contract.
pub fn random_bytes(env: &Env, purpose: &[u8]) -> Result<[u8; 32]> {
    let random = env.block.random.as_ref().ok_or(Error::MissingRandomness)?;
    Ok(ContractPrng::new(random.as_slice(), purpose).rand_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::{
        testing::{mock_dependencies, mock_env},
        ReplyOn,
    };

    /// Old token contracts (CosmWasm 0.10) lose the way back to the router if they are asked for a
    /// reply. Then the chain refuses the whole transaction. Only `make test-local` can show that.
    #[test]
    fn payments_do_not_ask_for_a_reply() {
        let mut deps = mock_dependencies();
        let token = |name: &str| TokenType::CustomToken {
            contract_addr: Addr::unchecked(name),
            token_code_hash: String::new(),
        };
        TOKEN_X.save(&mut deps.storage, &token("x")).unwrap();
        TOKEN_Y.save(&mut deps.storage, &token("y")).unwrap();

        for (x, y, messages) in [(1, 1, 3), (1, 0, 1), (0, 1, 1), (0, 0, 0)] {
            let response = pay_out(
                &mut deps.storage,
                &mock_env(),
                Response::new(),
                Bytes32::encode(x, y),
                &Addr::unchecked("alice"),
            )
            .unwrap();
            assert_eq!(response.messages.len(), messages);
            assert!(response
                .messages
                .iter()
                .all(|message| message.reply_on == ReplyOn::Never));
            // it is only locked between two payments
            assert_eq!(
                PENDING.may_load(&deps.storage).unwrap().is_some(),
                messages == 3
            );
            PENDING.remove(&mut deps.storage);
        }
    }
}
