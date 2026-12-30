//! The liquidity tokens inside of the pair: transfers, approvals, and who can read a balance.

use crate::harness::*;
use cosmwasm_std::{testing::mock_dependencies, to_binary, Addr, Binary, StdResult, Uint256};
use liquidity_book::interfaces::{
    lb_pair::{ExecuteMsg, QueryMsg},
    lb_token::{ExecuteAnswer, LbTokenBalance, QueryWithPermit, UserBalancesResponse},
};
use secret_toolkit::{
    crypto::secp256k1::PrivateKey,
    permit::{
        validate, Permit, PermitParams, PermitSignature, PubKey, SignedPermit, TokenPermissions,
    },
};
use serde::de::DeserializeOwned;

const IDS: std::ops::Range<u32> = ID_ONE - 60..ID_ONE + 60;

/// Alice has liquidity in five bins.
fn world() -> World {
    let mut w = World::new();
    let alice = addr("alice");
    w.deposit(&alice, &alice, 1_000_000, 1_000_000, spread(ID_ONE, 3))
        .unwrap();
    w
}

fn transfer(from: &str, to: &str, ids: Vec<u32>, amounts: Vec<Uint256>) -> ExecuteMsg {
    ExecuteMsg::BatchTransferFrom {
        from: from.into(),
        to: to.into(),
        ids,
        amounts,
    }
}

fn approve(spender: &str, approved: bool) -> ExecuteMsg {
    ExecuteMsg::ApproveForAll {
        spender: spender.into(),
        approved,
    }
}

fn set_key(w: &mut World, user: &str, key: &str) {
    let msg = ExecuteMsg::SetViewingKey {
        key: key.into(),
        padding: None,
    };
    w.exec_pair(&addr(user), &msg).unwrap();
}

// ---- transfers and approvals ----

#[test]
fn the_token_has_a_name() {
    let w = world();
    assert_eq!(
        w.query_pair::<String>(&QueryMsg::Name {}),
        "Liquidity Book Token"
    );
    assert_eq!(w.query_pair::<String>(&QueryMsg::Symbol {}), "LBT");
}

#[test]
fn transfers_move_balances_and_nothing_else() {
    let mut w = world();
    let (alice, bob) = (addr("alice"), addr("bob"));
    let ids = vec![ID_ONE - 1, ID_ONE + 1];
    let before: Vec<_> = ids.iter().map(|id| w.lp_balance(&alice, *id)).collect();
    let supplies: Vec<_> = ids.iter().map(|id| w.total_supply(*id)).collect();
    let one = Uint256::one();
    // a part of the first, all of the second
    w.exec_pair(
        &alice,
        &transfer("alice", "bob", ids.clone(), vec![one, before[1]]),
    )
    .unwrap();

    assert_eq!(w.lp_balance(&alice, ids[0]), before[0] - one);
    assert_eq!(w.lp_balance(&bob, ids[0]), one);
    assert_eq!(w.lp_balance(&alice, ids[1]), Uint256::zero());
    assert_eq!(w.lp_balance(&bob, ids[1]), before[1]);
    for (id, supply) in ids.iter().zip(supplies) {
        assert_eq!(w.total_supply(*id), supply);
    }
    // the new owner can withdraw
    w.burn(&bob, &bob, &bob, vec![ids[1]], vec![before[1]])
        .unwrap();
    let x = w.token_x.clone();
    assert_eq!(w.balance(&bob, &x), 333_333);
    w.assert_solvent(IDS);
}

#[test]
fn a_transfer_to_oneself_changes_nothing() {
    let mut w = world();
    let alice = addr("alice");
    let all = w.lp_balance(&alice, ID_ONE);
    w.exec_pair(&alice, &transfer("alice", "alice", vec![ID_ONE], vec![all]))
        .unwrap();
    assert_eq!(w.lp_balance(&alice, ID_ONE), all);
    let too_much = transfer("alice", "alice", vec![ID_ONE], vec![all + Uint256::one()]);
    assert_fails(w.exec_pair(&alice, &too_much), "Transfer exceeds balance");
}

#[test]
fn bad_transfers_are_refused() {
    let mut w = world();
    let (alice, mallory) = (addr("alice"), addr("mallory"));
    let pair = w.pair.address.to_string();
    let all = w.lp_balance(&alice, ID_ONE);
    let one = Uint256::one();
    let cases = [
        (
            &alice,
            transfer("alice", "bob", vec![], vec![]),
            "must be equal, and not zero",
        ),
        (
            &alice,
            transfer("alice", "bob", vec![ID_ONE], vec![one, one]),
            "must be equal",
        ),
        (
            &alice,
            transfer("alice", "bob", vec![ID_ONE], vec![all + one]),
            "Transfer exceeds",
        ),
        // the same bin twice
        (
            &alice,
            transfer("alice", "bob", vec![ID_ONE, ID_ONE], vec![all, one]),
            "exceeds",
        ),
        (
            &alice,
            transfer("alice", "bob", vec![1], vec![one]),
            "Transfer exceeds balance",
        ),
        (
            &alice,
            transfer("alice", &pair, vec![ID_ONE], vec![one]),
            "cannot",
        ),
        (&alice, transfer("alice", "X", vec![ID_ONE], vec![one]), ""),
        (
            &mallory,
            transfer("alice", "mallory", vec![ID_ONE], vec![one]),
            "not approved",
        ),
    ];
    for (sender, msg, error) in cases {
        assert_fails(w.exec_pair(sender, &msg), error);
    }
    assert_eq!(w.lp_balance(&alice, ID_ONE), all);
}

#[test]
fn an_approval_works_until_it_is_revoked() {
    let mut w = world();
    let (alice, bob, carol) = (addr("alice"), addr("bob"), addr("carol"));
    let one = Uint256::one();
    let take = transfer("alice", "bob", vec![ID_ONE], vec![one]);

    assert_fails(
        w.exec_pair(&alice, &approve("alice", true)),
        "cannot approve themselves",
    );
    w.exec_pair(&alice, &approve("X", true))
        .expect_err("not an address");
    w.exec_pair(&alice, &approve("bob", false)).unwrap(); // was not approved anyway

    w.exec_pair(&alice, &approve("bob", true)).unwrap();
    w.exec_pair(&bob, &take).unwrap();
    let all = w.lp_balance(&alice, ID_ONE);
    // to bob, from the liquidity of alice
    w.burn(
        &bob,
        &alice,
        &bob,
        vec![ID_ONE],
        vec![all / Uint256::from(2u8)],
    )
    .unwrap();
    // it does not work for others, or the other way around
    assert_fails(w.exec_pair(&carol, &take), "not approved");
    let back = transfer("bob", "alice", vec![ID_ONE], vec![one]);
    assert_fails(w.exec_pair(&alice, &back), "not approved");

    w.exec_pair(&alice, &approve("bob", false)).unwrap();
    assert_fails(w.exec_pair(&bob, &take), "not approved");
    assert_eq!(w.lp_balance(&bob, ID_ONE), one);
}

// ---- viewing keys ----

/// The answers to all private questions about alice.
fn ask(w: &World, key: &str) -> Vec<StdResult<Binary>> {
    let (account, key) = ("alice".to_string(), key.to_string());
    let queries = [
        QueryMsg::BalanceOf {
            account: account.clone(),
            key: key.clone(),
            id: ID_ONE,
        },
        QueryMsg::BalanceOfBatch {
            account: account.clone(),
            key: key.clone(),
            ids: vec![ID_ONE],
        },
        QueryMsg::UserBalances {
            account: account.clone(),
            key: key.clone(),
            page: None,
            page_size: None,
        },
        QueryMsg::IsApprovedForAll {
            owner: account,
            key,
            spender: "bob".into(),
        },
    ];
    queries
        .iter()
        .map(|query| {
            w.query::<serde_json_value::Value>(&w.pair, query)
                .map(|value| to_binary(&value).unwrap())
        })
        .collect()
}

/// Any answer, whatever its type.
mod serde_json_value {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Deserialize, Serialize)]
    #[serde(untagged)]
    pub enum Value {
        Bool(bool),
        Text(String),
        List(Vec<String>),
        Balances(liquidity_book::interfaces::lb_token::UserBalancesResponse),
    }
}

#[track_caller]
fn assert_refused(answers: Vec<StdResult<Binary>>) {
    for answer in answers {
        let error = answer.expect_err("a stranger got an answer").to_string();
        assert!(error.contains("Wrong viewing key"), "{error}");
    }
}

#[test]
fn balances_need_the_viewing_key() {
    let mut w = world();
    assert_refused(ask(&w, "")); // no key yet
    set_key(&mut w, "alice", "a secret");
    set_key(&mut w, "mallory", "guess");
    assert_refused(ask(&w, ""));
    assert_refused(ask(&w, "guess")); // only works for mallory
    for answer in ask(&w, "a secret") {
        answer.unwrap();
    }
    // a new key replaces the old one
    set_key(&mut w, "alice", "another");
    assert_refused(ask(&w, "a secret"));
}

#[test]
fn the_pair_can_choose_a_viewing_key() {
    let mut w = world();
    let mut create = |entropy: &str| {
        let msg = ExecuteMsg::CreateViewingKey {
            entropy: entropy.into(),
            padding: None,
        };
        let ExecuteAnswer::CreateViewingKey { key } =
            data(&w.exec_pair(&addr("alice"), &msg).unwrap());
        for answer in ask(&w, &key) {
            answer.unwrap();
        }
        key
    };
    let first = create("entropy");
    let second = create("entropy"); // not only made from what the user sends
    assert_ne!(first, second);
    assert_refused(ask(&w, &first));
}

/// The sender, the text that they choose and the time are not secret.
#[test]
fn a_new_viewing_key_cannot_be_guessed() {
    let mut w = World::without_pair();
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    w.set_preset(25, false).unwrap();

    let pairs = [(10, 7), (25, 8)].map(|(bin_step, random)| {
        w.app
            .update_block(|block| block.random = Some(vec![random; 32].into()));
        w.create_pair(&x, &y, ID_ONE, bin_step).unwrap()
    });
    // both keys are made in the same block
    let keys = pairs.map(|pair| {
        let msg = ExecuteMsg::CreateViewingKey {
            entropy: "entropy".into(),
            padding: None,
        };
        let res = w.exec(&addr("alice"), &pair, &msg).unwrap();
        let ExecuteAnswer::CreateViewingKey { key } = data(&res);
        key
    });
    assert_ne!(
        keys[0], keys[1],
        "the secret of the pair makes no difference"
    );
}

#[test]
fn balances_can_be_listed() {
    let mut w = world();
    set_key(&mut w, "alice", "key");
    set_key(&mut w, "bob", "key");
    let list = |w: &World, account: &str, page, page_size| {
        w.query_pair::<UserBalancesResponse>(&QueryMsg::UserBalances {
            account: account.into(),
            key: "key".into(),
            page,
            page_size,
        })
    };
    let all = list(&w, "alice", None, None);
    assert_eq!((all.total, all.balances.len()), (5, 5));
    let supply = |w: &World, balances: &[LbTokenBalance]| {
        balances
            .iter()
            .all(|item| item.balance == w.total_supply(item.id))
    };
    assert!(supply(&w, &all.balances));

    let mut pages = vec![];
    for page in 0..3 {
        pages.extend(list(&w, "alice", Some(page), Some(2)).balances);
    }
    assert_eq!(pages, all.balances);
    assert_eq!(
        list(&w, "alice", Some(u32::MAX), Some(u32::MAX)).balances,
        []
    );
    assert_eq!(
        list(&w, "bob", None, None),
        UserBalancesResponse {
            balances: vec![],
            total: 0
        }
    );

    // a bin without liquidity leaves the list
    let alice = addr("alice");
    let shares = w.lp_balance(&alice, ID_ONE);
    w.burn(&alice, &alice, &alice, vec![ID_ONE], vec![shares])
        .unwrap();
    set_key(&mut w, "alice", "key");
    let left = list(&w, "alice", None, None);
    assert_eq!(left.total, 4);
    assert!(left.balances.iter().all(|item| item.id != ID_ONE));
}

// ---- permits ----

/// Signs a permit with a private key, and returns it with the address that belongs to the key.
fn sign(
    private_key: u8,
    name: &str,
    token: &Addr,
    permissions: Vec<TokenPermissions>,
) -> (Permit, Addr) {
    let deps = mock_dependencies();
    let params = PermitParams {
        allowed_tokens: vec![token.to_string()],
        permit_name: name.to_string(),
        chain_id: "secret-4".to_string(),
        permissions,
    };
    let key = PrivateKey::parse(&[private_key; 32]).unwrap();
    let message = to_binary(&SignedPermit::from_params(&params)).unwrap();
    let permit = Permit {
        signature: PermitSignature {
            pub_key: PubKey {
                r#type: "tendermint/PubKeySecp256k1".to_string(),
                value: Binary::from(key.pubkey().serialize_compressed()),
            },
            signature: Binary::from(key.sign(&message, deps.api).serialize()),
        },
        params,
    };
    let account = validate(deps.as_ref(), "none", &permit, token.to_string(), None).unwrap();
    (permit, Addr::unchecked(account))
}

fn with_permit<T: DeserializeOwned>(
    w: &World,
    permit: &Permit,
    query: QueryWithPermit,
) -> StdResult<T> {
    w.query(
        &w.pair,
        &QueryMsg::WithPermit {
            permit: permit.clone(),
            query,
        },
    )
}

fn permit_queries() -> [QueryWithPermit; 4] {
    [
        QueryWithPermit::BalanceOf { id: ID_ONE },
        QueryWithPermit::BalanceOfBatch {
            ids: vec![ID_ONE, 1],
        },
        QueryWithPermit::UserBalances {
            page: None,
            page_size: None,
        },
        QueryWithPermit::IsApprovedForAll {
            spender: "bob".into(),
        },
    ]
}

#[test]
fn a_permit_answers_for_the_account_that_signed_it() {
    let mut w = world();
    let pair = w.pair.address.clone();
    let (permit, owner) = sign(1, "permit", &pair, vec![TokenPermissions::Owner]);
    let half = w.lp_balance(&addr("alice"), ID_ONE) / Uint256::from(2u8);
    let give = transfer("alice", owner.as_str(), vec![ID_ONE], vec![half]);
    w.exec_pair(&addr("alice"), &give).unwrap();
    w.exec_pair(&owner, &approve("bob", true)).unwrap();

    let [one, batch, list, approved] = permit_queries();
    assert_eq!(with_permit::<Uint256>(&w, &permit, one).unwrap(), half);
    let balances: Vec<Uint256> = with_permit(&w, &permit, batch).unwrap();
    assert_eq!(balances, [half, Uint256::zero()]);
    let balances: UserBalancesResponse = with_permit(&w, &permit, list).unwrap();
    assert_eq!(
        balances.balances,
        [LbTokenBalance {
            id: ID_ONE,
            balance: half
        }]
    );
    assert!(with_permit::<bool>(&w, &permit, approved).unwrap());
}

#[test]
fn a_permit_needs_the_right_permission() {
    let w = world();
    let answers = |permissions: Vec<TokenPermissions>| {
        let (permit, _) = sign(1, "permit", &w.pair.address, permissions);
        permit_queries().map(|query| {
            match with_permit::<serde_json_value::Value>(&w, &permit, query) {
                Ok(_) => true,
                Err(error) => {
                    assert!(
                        error.to_string().contains("does not allow this query"),
                        "{error}"
                    );
                    false
                }
            }
        })
    };
    use TokenPermissions::*;
    assert_eq!(answers(vec![Owner]), [true; 4]);
    assert_eq!(answers(vec![Balance]), [true, true, true, false]);
    assert_eq!(answers(vec![Allowance]), [false, false, false, true]);
    assert_eq!(answers(vec![Balance, Allowance]), [true; 4]);
    assert_eq!(answers(vec![History]), [false; 4]);
    assert_eq!(answers(vec![]), [false; 4]);
}

#[test]
fn false_permits_are_refused() {
    let mut w = world();
    let pair = w.pair.address.clone();
    let owner_only = vec![TokenPermissions::Owner];
    let (permit, owner) = sign(1, "permit", &pair, owner_only.clone());
    let error = |w: &World, permit: &Permit| {
        with_permit::<Uint256>(w, permit, QueryWithPermit::BalanceOf { id: ID_ONE })
            .expect_err("the permit should be refused")
            .to_string()
    };

    // for another contract
    let (other, _) = sign(1, "permit", &w.token_x.address, owner_only.clone());
    assert!(error(&w, &other).contains("doesn't apply to token"));
    // changed after it was signed
    let (mut changed, _) = sign(1, "permit", &pair, vec![TokenPermissions::History]);
    changed.params.permissions = owner_only.clone();
    assert!(error(&w, &changed).contains("Failed to verify signatures"));
    // signed by somebody else
    let mut stolen = permit.clone();
    stolen.signature.signature = sign(2, "permit", &pair, owner_only.clone())
        .0
        .signature
        .signature;
    assert!(error(&w, &stolen).contains("Failed to verify signatures"));

    // revoked, which others cannot do
    let revoke = ExecuteMsg::RevokePermit {
        permit_name: "permit".into(),
        padding: None,
    };
    w.exec_pair(&addr("mallory"), &revoke).unwrap();
    with_permit::<Uint256>(&w, &permit, QueryWithPermit::BalanceOf { id: ID_ONE }).unwrap();
    w.exec_pair(&owner, &revoke).unwrap();
    assert!(error(&w, &permit).contains("was revoked by account"));
    // other permits of the same account still work
    let (second, _) = sign(1, "second", &pair, owner_only);
    with_permit::<Uint256>(&w, &second, QueryWithPermit::BalanceOf { id: ID_ONE }).unwrap();
}
