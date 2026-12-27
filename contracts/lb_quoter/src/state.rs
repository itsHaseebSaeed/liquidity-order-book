use cosmwasm_std::ContractInfo;
use secret_toolkit::storage::Item;

pub static FACTORY_V2_2: Item<ContractInfo> = Item::new(b"factory_v2_2");
pub static ROUTER_V2_2: Item<ContractInfo> = Item::new(b"router_v2_2");
