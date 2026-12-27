use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Binary, StdResult, Storage};
use ethnum::U256;
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_factory::ILbFactory,
        lb_pair::{ContractStatus, ExecuteMsg},
    },
    libraries::{
        hooks::HooksParameters,
        math::{bit_math::BitMath, u24::U24},
        Bytes32, OracleSample, PairParameters,
    },
};
use secret_toolkit::{
    serialization::{Bincode2, Json},
    storage::{Item, Keymap, KeymapBuilder, WithoutIter},
};

pub static CONTRACT_STATUS: Item<ContractStatus, Json> = Item::new(b"contract_status");
/// The keys that the pair uses to look up its own token balances.
pub static VIEWING_KEY_X: Item<String> = Item::new(b"viewing_key_x");
pub static VIEWING_KEY_Y: Item<String> = Item::new(b"viewing_key_y");

pub static FACTORY: Item<ILbFactory> = Item::new(b"lb_factory");

pub static TOKEN_X: Item<TokenType, Json> = Item::new(b"token_x");
pub static TOKEN_Y: Item<TokenType, Json> = Item::new(b"token_y");
pub static BIN_STEP: Item<u16> = Item::new(b"bin_step");

/// The reserves of each bin.
pub static BINS: Keymap<u32, Bytes32, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"bin_map").without_iter().build();

pub static TREE: TreeUint24 = TreeUint24; // see implementation below
pub static ORACLE: Keymap<u16, OracleSample, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"oracle").without_iter().build();

pub static PARAMETERS: Item<PairParameters> = Item::new(b"pair_parameters");
/// All tokens that the pair knows about: the reserves of all bins plus the protocol fees.
pub static RESERVES: Item<Bytes32> = Item::new(b"reserves");
/// Fees that the protocol can collect.
pub static PROTOCOL_FEES: Item<Bytes32> = Item::new(b"protocol_fees");
pub static HOOKS_PARAMETERS: Item<Option<HooksParameters>, Json> = Item::new(b"hooks_parameters");

/// What the pair is in the middle of, while other contracts are running. It does nothing else in the
/// meantime.
pub static PENDING: Item<Pending, Json> = Item::new(b"pending");

#[cw_serde]
pub enum Pending {
    /// An action that waits until the hooks contract has been told about it.
    Action { sender: Addr, msg: ExecuteMsg },
    /// Two tokens are being paid out. Until the second payment is done, that token is still in the
    /// pair but not in its books, so it looks like a payment by whoever calls the pair.
    Payout {
        /// What the action returns in the end.
        data: Option<Binary>,
    },
}

static LEVEL0: Item<Bytes32> = Item::new(b"bin_tree_level0");
static LEVEL1: Keymap<Bytes32, Bytes32, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"bin_tree_level1")
        .without_iter()
        .build();
static LEVEL2: Keymap<Bytes32, Bytes32, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"bin_tree_level2")
        .without_iter()
        .build();

/// The ids of all bins that have liquidity.
///
/// Can store 256^3 = 2^24 values. Each bit of the lowest level says whether a bin has liquidity, and
/// each bit of the other levels says whether there is any bit set below it.
pub struct TreeUint24;

impl TreeUint24 {
    #[cfg(test)]
    pub fn contains(&self, storage: &dyn Storage, id: u32) -> bool {
        let key2 = U256::from(id) >> 8u8;

        let bucket = U256::from_le_bytes(
            LEVEL2
                .get(storage, &key2.to_le_bytes())
                .unwrap_or([0u8; 32]),
        );

        let bit_position = U256::ONE << (id & 255u32);

        (bucket & bit_position) != U256::ZERO
    }

    pub fn add(&self, storage: &mut dyn Storage, id: u32) -> StdResult<bool> {
        let key2 = U256::from(id) >> 8u8;

        let leaves = U256::from_le_bytes(
            LEVEL2
                .get(storage, &key2.to_le_bytes())
                .unwrap_or([0u8; 32]),
        );
        let new_leaves = leaves | U256::ONE << (id & u8::MAX as u32);

        if leaves != new_leaves {
            LEVEL2.insert(storage, &key2.to_le_bytes(), &new_leaves.to_le_bytes())?;

            if leaves == U256::ZERO {
                let key1 = key2 >> 8u8;
                let leaves = U256::from_le_bytes(
                    LEVEL1
                        .get(storage, &key1.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                let value1 = leaves | (U256::ONE << (key2 & U256::from(u8::MAX)));

                LEVEL1.insert(storage, &key1.to_le_bytes(), &value1.to_le_bytes())?;

                if leaves == U256::ZERO {
                    let value0 = U256::from_le_bytes(LEVEL0.load(storage).unwrap_or([0u8; 32]))
                        | (U256::ONE << (key1 & U256::from(u8::MAX)));
                    LEVEL0.save(storage, &value0.to_le_bytes())?;
                }
            }
            return Ok(true);
        }

        Ok(false)
    }

    pub fn remove(&self, storage: &mut dyn Storage, id: u32) -> StdResult<bool> {
        let key2 = U256::from(id) >> 8u8;

        let leaves = U256::from_le_bytes(
            LEVEL2
                .get(storage, &key2.to_le_bytes())
                .unwrap_or([0u8; 32]),
        );
        let new_leaves = leaves & !(U256::ONE << (id & u8::MAX as u32));

        if leaves != new_leaves {
            LEVEL2.insert(storage, &key2.to_le_bytes(), &new_leaves.to_le_bytes())?;

            if new_leaves == U256::ZERO {
                let key1 = key2 >> 8u8;
                let leaves = U256::from_le_bytes(
                    LEVEL1
                        .get(storage, &key1.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                let value1 = leaves & !(U256::ONE << (key2 & U256::from(u8::MAX)));
                LEVEL1.insert(storage, &key1.to_le_bytes(), &value1.to_le_bytes())?;

                if value1 == U256::ZERO {
                    let value0 = U256::from_le_bytes(LEVEL0.load(storage).unwrap_or([0u8; 32]))
                        & !(U256::ONE << (key1 & U256::from(u8::MAX)));
                    LEVEL0.save(storage, &value0.to_le_bytes())?;
                }
            }
            return Ok(true);
        }

        Ok(false)
    }

    /// Finds the first `id` in the tree that is less than or equal to the given `id`.
    ///
    /// Returns the found `id`, or `U24::MAX` if there is no such `id` in the tree.
    pub fn find_first_right(&self, storage: &dyn Storage, id: u32) -> u32 {
        let mut leaves: U256;

        let key2 = U256::from(id >> 8);
        let mut bit = (id & u32::from(u8::MAX)) as u8;

        if bit != 0 {
            leaves = U256::from_le_bytes(
                LEVEL2
                    .get(storage, &key2.to_le_bytes())
                    .unwrap_or([0u8; 32]),
            );
            let closest_bit = Self::_closest_bit_right(leaves, bit);

            if closest_bit != U256::MAX {
                return (key2 << 8u8).as_u32() | closest_bit.as_u32();
            }
        }

        let key1 = key2 >> 8u8;
        bit = (key2 & U256::from(u8::MAX)).as_u8();

        if bit != 0 {
            leaves = U256::from_le_bytes(
                LEVEL1
                    .get(storage, &key1.to_le_bytes())
                    .unwrap_or([0u8; 32]),
            );
            let closest_bit = Self::_closest_bit_right(leaves, bit);

            if closest_bit != U256::MAX {
                let key2 = key1 << 8u8 | closest_bit;
                leaves = U256::from_le_bytes(
                    LEVEL2
                        .get(storage, &key2.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                return (key2 << 8u8).as_u32() | BitMath::most_significant_bit(leaves) as u32;
            }
        }

        bit = (key1 & U256::from(u8::MAX)).as_u8();

        if bit != 0 {
            leaves = U256::from_le_bytes(LEVEL0.load(storage).unwrap_or([0u8; 32]));
            let closest_bit = Self::_closest_bit_right(leaves, bit);

            if closest_bit != U256::MAX {
                let key1 = closest_bit;
                leaves = U256::from_le_bytes(
                    LEVEL1
                        .get(storage, &key1.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                let key2 = key1 << 8u8 | U256::from(BitMath::most_significant_bit(leaves));
                leaves = U256::from_le_bytes(
                    LEVEL2
                        .get(storage, &key2.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                return (key2 << 8u8).as_u32() | BitMath::most_significant_bit(leaves) as u32;
            }
        }

        U24::MAX
    }

    /// Finds the first `id` in the tree that is greater than or equal to the given `id`.
    ///
    /// Returns the found `id`, or `0` if there is no such `id` in the tree.
    pub fn find_first_left(&self, storage: &dyn Storage, id: u32) -> u32 {
        let mut leaves: U256;

        let key2 = U256::from(id >> 8);
        let mut bit = (id & u32::from(u8::MAX)) as u8;

        if bit != u8::MAX {
            leaves = U256::from_le_bytes(
                LEVEL2
                    .get(storage, &key2.to_le_bytes())
                    .unwrap_or([0u8; 32]),
            );
            let closest_bit = Self::_closest_bit_left(leaves, bit);

            if closest_bit != U256::MAX {
                return (key2 << 8u8).as_u32() | closest_bit.as_u32();
            }
        }

        let key1 = key2 >> 8u8;
        bit = (key2 & U256::from(u8::MAX)).as_u8();

        if bit != u8::MAX {
            leaves = U256::from_le_bytes(
                LEVEL1
                    .get(storage, &key1.to_le_bytes())
                    .unwrap_or([0u8; 32]),
            );
            let closest_bit = Self::_closest_bit_left(leaves, bit);

            if closest_bit != U256::MAX {
                let key2 = key1 << 8u8 | closest_bit;
                leaves = U256::from_le_bytes(
                    LEVEL2
                        .get(storage, &key2.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                return (key2 << 8u8).as_u32() | BitMath::least_significant_bit(leaves) as u32;
            }
        }

        bit = (key1 & U256::from(u8::MAX)).as_u8();

        if bit != u8::MAX {
            leaves = U256::from_le_bytes(LEVEL0.load(storage).unwrap_or([0u8; 32]));
            let closest_bit = Self::_closest_bit_left(leaves, bit);

            if closest_bit != U256::MAX {
                let key1 = closest_bit;
                leaves = U256::from_le_bytes(
                    LEVEL1
                        .get(storage, &key1.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                let key2 = key1 << 8u8 | U256::from(BitMath::least_significant_bit(leaves));
                leaves = U256::from_le_bytes(
                    LEVEL2
                        .get(storage, &key2.to_le_bytes())
                        .unwrap_or([0u8; 32]),
                );

                return (key2 << 8u8).as_u32() | BitMath::least_significant_bit(leaves) as u32;
            }
        }

        0u32
    }

    /// Helper function: finds the first bit in the given `leaves` that is strictly lower than the given `bit`.
    ///
    /// Returns the found bit, or `U256::MAX` if there is no such bit.
    fn _closest_bit_right(leaves: U256, bit: u8) -> U256 {
        BitMath::closest_bit_right(leaves, bit - 1)
    }

    /// Helper function: finds the first bit in the given `leaves` that is strictly higher than the given `bit`.
    ///
    /// Returns the found bit, or `U256::MAX` if there is no such bit.
    fn _closest_bit_left(leaves: U256, bit: u8) -> U256 {
        BitMath::closest_bit_left(leaves, bit + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::testing::MockStorage;
    use std::collections::BTreeSet;

    /// Bins of different leaves, branches and trunks of the tree, and both ends.
    const IDS: [u32; 14] = [
        1, 2, 255, 256, 257, 65_535, 65_536, 65_537, 8_388_607, 8_388_608, 8_388_609, 8_454_144,
        16_777_213, 16_777_214,
    ];

    fn check(storage: &MockStorage, expected: &BTreeSet<u32>) {
        for id in IDS {
            assert_eq!(TREE.contains(storage, id), expected.contains(&id), "{id}");
            assert_eq!(
                TREE.find_first_right(storage, id),
                expected
                    .range(..id)
                    .next_back()
                    .copied()
                    .unwrap_or(U24::MAX),
                "right of {id} in {expected:?}"
            );
            assert_eq!(
                TREE.find_first_left(storage, id),
                expected.range(id + 1..).next().copied().unwrap_or(0),
                "left of {id} in {expected:?}"
            );
        }
    }

    #[test]
    fn the_tree_is_a_sorted_set() {
        let mut storage = MockStorage::new();
        let mut expected = BTreeSet::new();
        check(&storage, &expected);

        // add and remove in an order that empties every level at some point
        for step in 0..3 {
            for i in 0..IDS.len() {
                let id = IDS[(i * 5 + step) % IDS.len()];
                assert_eq!(TREE.add(&mut storage, id).unwrap(), expected.insert(id));
                assert!(!TREE.add(&mut storage, id).unwrap());
                check(&storage, &expected);
            }
            for i in 0..IDS.len() {
                let id = IDS[(i * 3 + step) % IDS.len()];
                assert_eq!(TREE.remove(&mut storage, id).unwrap(), expected.remove(&id));
                assert!(!TREE.remove(&mut storage, id).unwrap());
                check(&storage, &expected);
            }
            assert!(expected.is_empty());
            assert_eq!(LEVEL0.load(&storage).unwrap(), [0u8; 32]);
        }
    }
}
