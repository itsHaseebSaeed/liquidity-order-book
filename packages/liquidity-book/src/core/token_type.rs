use super::TokenAmount;
use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Api, ContractInfo, CosmosMsg, Deps, StdError, StdResult, Uint128};
use secret_toolkit::snip20;

#[cw_serde]
pub enum TokenType {
    CustomToken {
        contract_addr: Addr,
        token_code_hash: String,
    },
    NativeToken {
        denom: String,
    },
}

impl TokenType {
    pub fn unique_key(&self) -> String {
        match self {
            TokenType::NativeToken { denom, .. } => denom.to_string(),
            TokenType::CustomToken { contract_addr, .. } => contract_addr.to_string(),
        }
    }

    /// Returns the token if it is a SNIP-20 contract with a valid address.
    ///
    /// Native coins return `None`. Contracts hold and move them in a different way, so users wrap
    /// them first.
    pub fn validate_snip20(&self, api: &dyn Api) -> StdResult<Option<ContractInfo>> {
        match self {
            TokenType::CustomToken {
                contract_addr,
                token_code_hash,
            } => Ok(Some(ContractInfo {
                address: api.addr_validate(contract_addr.as_str())?,
                code_hash: token_code_hash.clone(),
            })),
            TokenType::NativeToken { .. } => Ok(None),
        }
    }

    pub fn is_custom_token(&self) -> bool {
        match self {
            TokenType::NativeToken { .. } => false,
            TokenType::CustomToken { .. } => true,
        }
    }

    pub fn is_native_token(&self) -> bool {
        match self {
            TokenType::NativeToken { .. } => true,
            TokenType::CustomToken { .. } => false,
        }
    }

    pub fn query_decimals(&self, deps: &Deps) -> StdResult<u8> {
        match self {
            TokenType::CustomToken {
                contract_addr,
                token_code_hash,
                ..
            } => Ok(snip20::token_info_query(
                deps.querier,
                0,
                token_code_hash.clone(),
                contract_addr.to_string(),
            )?
            .decimals),
            TokenType::NativeToken { denom } => match denom.as_str() {
                "uscrt" => Ok(6),
                _ => Err(StdError::generic_err(
                    "Cannot retrieve decimals for native token",
                )),
            },
        }
    }

    pub fn new_amount(&self, amount: impl Into<Uint128> + Copy) -> TokenAmount {
        TokenAmount {
            token: self.clone(),
            amount: amount.into(),
        }
    }
}

impl From<ContractInfo> for TokenType {
    fn from(value: ContractInfo) -> Self {
        Self::CustomToken {
            contract_addr: value.address,
            token_code_hash: value.code_hash,
        }
    }
}

impl TokenType {
    pub fn query_balance(
        &self,
        deps: Deps,
        exchange_addr: String,
        viewing_key: String,
    ) -> StdResult<Uint128> {
        match self {
            TokenType::NativeToken { denom, .. } => {
                let result = deps.querier.query_balance(exchange_addr, denom)?;
                Ok(result.amount)
            }
            TokenType::CustomToken {
                contract_addr,
                token_code_hash,
                ..
            } => snip20::balance_query(
                deps.querier,
                deps.api.addr_validate(&exchange_addr)?.to_string(),
                viewing_key,
                0,
                token_code_hash.clone(),
                contract_addr.to_string(),
            )
            .map(|balance| balance.amount),
        }
    }

    pub fn into_contract_info(&self) -> Option<ContractInfo> {
        match self {
            TokenType::CustomToken {
                contract_addr,
                token_code_hash,
                ..
            } => Some(ContractInfo {
                address: contract_addr.clone(),
                code_hash: token_code_hash.clone(),
            }),
            TokenType::NativeToken { .. } => None,
        }
    }
}

impl TokenType {
    /// The message that sends tokens from the contract to the recipient. `None` if the amount is zero.
    ///
    /// This is a `Transfer` and not a `Send`: `Send` calls the recipient, who could then act while
    /// the payer is only halfway through its own messages.
    pub fn transfer(&self, amount: Uint128, recipient: &Addr) -> StdResult<Option<CosmosMsg>> {
        self.message(
            amount,
            snip20::HandleMsg::Transfer {
                recipient: recipient.to_string(),
                amount,
                padding: None,
                memo: None,
            },
        )
    }

    /// The message that takes tokens from an owner who gave the contract an allowance. `None` if
    /// the amount is zero.
    pub fn transfer_from(
        &self,
        amount: Uint128,
        owner: &Addr,
        recipient: &Addr,
    ) -> StdResult<Option<CosmosMsg>> {
        self.message(
            amount,
            snip20::HandleMsg::TransferFrom {
                owner: owner.to_string(),
                recipient: recipient.to_string(),
                amount,
                padding: None,
                memo: None,
            },
        )
    }

    fn message(&self, amount: Uint128, msg: snip20::HandleMsg) -> StdResult<Option<CosmosMsg>> {
        let TokenType::CustomToken {
            contract_addr,
            token_code_hash,
        } = self
        else {
            return Err(StdError::generic_err("Only SNIP-20 tokens are supported!"));
        };
        if amount.is_zero() {
            return Ok(None);
        }
        msg.to_cosmos_msg(0, token_code_hash.clone(), contract_addr.to_string(), None)
            .map(Some)
    }
}
