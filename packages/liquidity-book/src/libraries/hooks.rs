//! ### Liquidity Book Hooks Library
//! Author: Haseeb Saeed
//!
//! A pair can have a hooks contract, which it calls before and after certain actions. The flags say
//! which of the calls the hooks contract wants to receive.

use crate::interfaces::lb_hooks::ExecuteMsg;
use cosmwasm_schema::cw_serde;
use cosmwasm_std::{to_binary, StdResult, WasmMsg};

// NOTE: Bits 2 and 3 are reserved. They are the flash loan flags of Joe v2.
pub const BEFORE_SWAP: u16 = 1 << 0;
pub const AFTER_SWAP: u16 = 1 << 1;
pub const BEFORE_MINT: u16 = 1 << 4;
pub const AFTER_MINT: u16 = 1 << 5;
pub const BEFORE_BURN: u16 = 1 << 6;
pub const AFTER_BURN: u16 = 1 << 7;
pub const BEFORE_TRANSFER: u16 = 1 << 8;
pub const AFTER_TRANSFER: u16 = 1 << 9;

/// All the flags that have a meaning.
pub const ALL_FLAGS: u16 = BEFORE_SWAP
    | AFTER_SWAP
    | BEFORE_MINT
    | AFTER_MINT
    | BEFORE_BURN
    | AFTER_BURN
    | BEFORE_TRANSFER
    | AFTER_TRANSFER;

#[cw_serde]
pub struct HooksParameters {
    /// Address of the hooks contract
    pub address: String,
    /// Code hash of the hooks contract
    pub code_hash: String,
    /// Which calls the hooks contract receives
    pub flags: u16,
}

impl HooksParameters {
    pub fn set_flag(&mut self, flag: u16) {
        self.flags |= flag;
    }

    pub fn has_flag(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    /// Returns true if every flag that is set has a meaning.
    pub fn is_valid(&self) -> bool {
        self.flags & !ALL_FLAGS == 0
    }

    /// The message that makes this call to the hooks contract.
    pub fn call(&self, msg: &ExecuteMsg) -> StdResult<WasmMsg> {
        Ok(WasmMsg::Execute {
            contract_addr: self.address.clone(),
            code_hash: self.code_hash.clone(),
            msg: to_binary(msg)?,
            funds: vec![],
        })
    }
}

/// The message for the hooks contract, if there is one and it has set the `flag`.
pub fn notify(
    hooks_parameters: &Option<HooksParameters>,
    flag: u16,
    msg: impl FnOnce() -> ExecuteMsg,
) -> StdResult<Option<WasmMsg>> {
    match hooks_parameters {
        Some(hooks) if hooks.has_flag(flag) => hooks.call(&msg()).map(Some),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAGS: [u16; 8] = [
        BEFORE_SWAP,
        AFTER_SWAP,
        BEFORE_MINT,
        AFTER_MINT,
        BEFORE_BURN,
        AFTER_BURN,
        BEFORE_TRANSFER,
        AFTER_TRANSFER,
    ];

    fn hooks(flags: u16) -> HooksParameters {
        HooksParameters {
            address: "hooks".to_string(),
            code_hash: "hash".to_string(),
            flags,
        }
    }

    fn message() -> ExecuteMsg {
        ExecuteMsg::BeforeSwap {
            sender: "sender".to_string(),
            to: "to".to_string(),
            swap_for_y: true,
            amounts_in: [1u8; 32],
        }
    }

    #[test]
    fn only_the_chosen_calls_are_made() {
        for set in FLAGS {
            for asked in FLAGS {
                let msg = notify(&Some(hooks(set)), asked, message).unwrap();
                assert_eq!(msg.is_some(), set == asked);
            }
        }
        assert_eq!(notify(&None, BEFORE_SWAP, message).unwrap(), None);
        assert_eq!(notify(&Some(hooks(0)), BEFORE_SWAP, message).unwrap(), None);
    }

    #[test]
    fn the_call_goes_to_the_hooks_contract() {
        let msg = notify(&Some(hooks(ALL_FLAGS)), BEFORE_SWAP, message).unwrap();
        assert_eq!(
            msg,
            Some(WasmMsg::Execute {
                contract_addr: "hooks".to_string(),
                code_hash: "hash".to_string(),
                msg: to_binary(&message()).unwrap(),
                funds: vec![],
            })
        );
    }

    #[test]
    fn flags_without_a_meaning_are_invalid() {
        assert!(hooks(0).is_valid());
        assert!(hooks(ALL_FLAGS).is_valid());
        for bit in [2, 3, 10, 11, 12, 13, 14, 15] {
            assert!(!hooks(1 << bit).is_valid());
            assert!(!hooks(ALL_FLAGS | 1 << bit).is_valid());
        }

        let mut parameters = hooks(0);
        parameters.set_flag(BEFORE_SWAP);
        parameters.set_flag(AFTER_BURN);
        assert_eq!(parameters.flags, BEFORE_SWAP | AFTER_BURN);
    }
}
