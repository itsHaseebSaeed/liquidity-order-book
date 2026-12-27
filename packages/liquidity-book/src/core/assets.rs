use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Api, ContractInfo, StdResult};

/// A contract that does not contain a validated address.
/// Should be accepted as user input because we shouldn't assume addresses are verified Addrs.
/// https://docs.rs/cosmwasm-std/latest/cosmwasm_std/struct.Addr.html
#[derive(Hash, Eq, Default)]
#[cw_serde]
pub struct RawContract {
    pub address: String,
    pub code_hash: String,
}

impl RawContract {
    pub fn validate(self, api: &dyn Api) -> StdResult<ContractInfo> {
        Ok(ContractInfo {
            address: api.addr_validate(&self.address)?,
            code_hash: self.code_hash,
        })
    }
}

impl From<ContractInfo> for RawContract {
    fn from(item: ContractInfo) -> Self {
        RawContract {
            address: item.address.into(),
            code_hash: item.code_hash,
        }
    }
}
