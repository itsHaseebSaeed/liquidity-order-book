use cosmwasm_std::Binary;

/// Pads an answer with spaces, up to a multiple of `block_size`.
///
/// Answers are encrypted, but everybody can see how long they are. Without the padding, the length
/// tells how many digits a balance has.
pub fn pad_answer(mut answer: Binary, block_size: usize) -> Binary {
    let padded = answer.0.len().next_multiple_of(block_size);
    answer.0.resize(padded, b' ');
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::{from_binary, to_binary, Uint256};

    #[test]
    fn answers_of_all_sizes_look_the_same() {
        for value in [Uint256::zero(), Uint256::from(12_345u128), Uint256::MAX] {
            let padded = pad_answer(to_binary(&value).unwrap(), 256);
            assert_eq!(padded.len(), 256);
            assert_eq!(from_binary::<Uint256>(&padded).unwrap(), value);
        }
        assert_eq!(pad_answer(Binary::from(vec![b'1'; 256]), 256).len(), 256);
        assert_eq!(pad_answer(Binary::from(vec![b'1'; 257]), 256).len(), 512);
    }
}
