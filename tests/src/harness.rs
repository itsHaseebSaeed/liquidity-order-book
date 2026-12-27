//! A simulated chain running the contracts of this repository.

use crate::{compat, tokens};
use anyhow::Result as AnyResult;
use cosmwasm_std::{
    from_binary, to_binary, Addr, Binary, BlockInfo, Coin, ContractInfo, Empty, Reply, StdResult,
    SubMsgResult, Timestamp, Uint128, Uint256,
};
use liquidity_book::{
    core::TokenType,
    interfaces::{lb_factory, lb_pair, lb_router},
    libraries::{Bytes32, LiquidityConfigurations},
};
use serde::{
    de::{DeserializeOwned, IgnoredAny},
    Serialize,
};
use shade_protocol::{
    multi_test::{App, AppResponse, Contract, ContractWrapper, Executor},
    snip20,
};

pub const ID_ONE: u32 = 1 << 23;
pub const PRECISION: u64 = 1_000_000_000_000_000_000;
pub const START_TIME: u64 = 1_700_000_000;

// Avalanche market config for 10bps
pub const DEFAULT_BIN_STEP: u16 = 10;
pub const DEFAULT_BASE_FACTOR: u16 = 5_000;
pub const DEFAULT_FILTER_PERIOD: u16 = 30;
pub const DEFAULT_DECAY_PERIOD: u16 = 600;
pub const DEFAULT_REDUCTION_FACTOR: u16 = 5_000;
pub const DEFAULT_VARIABLE_FEE_CONTROL: u32 = 40_000;
pub const DEFAULT_PROTOCOL_SHARE: u16 = 1_000;
pub const DEFAULT_MAX_VOLATILITY_ACCUMULATOR: u32 = 350_000;

pub fn addr(name: &str) -> Addr {
    Addr::unchecked(name)
}

/// The message of the innermost error, which is what the failing contract returned.
pub fn root(err: anyhow::Error) -> String {
    err.root_cause().to_string()
}

#[track_caller]
pub fn assert_fails<T: std::fmt::Debug>(res: AnyResult<T>, expected: &str) {
    let message = root(res.expect_err("the call should have failed"));
    assert!(
        message.contains(expected),
        "expected an error containing {expected:?}, got {message:?}"
    );
}

/// The value of an attribute of the first event of type `ty` (without the `wasm-` prefix).
pub fn event_attributes(res: &AppResponse, ty: &str, key: &str) -> Vec<String> {
    res.events
        .iter()
        .filter(|event| event.ty == format!("wasm-{ty}"))
        .flat_map(|event| event.attributes.iter())
        .filter(|attribute| attribute.key == key)
        .map(|attribute| attribute.value.clone())
        .collect()
}

/// What a contract returned as data.
#[track_caller]
pub fn data<T: DeserializeOwned>(res: &AppResponse) -> T {
    from_binary(res.data.as_ref().expect("no data")).unwrap()
}

pub struct World {
    pub app: App,
    pub admin: Addr,
    pub fee_recipient: Addr,
    pub factory: ContractInfo,
    pub router: ContractInfo,
    pub quoter: ContractInfo,
    pub token_x: ContractInfo,
    pub token_y: ContractInfo,
    pub token_z: ContractInfo,
    pub pair: ContractInfo,
}

impl World {
    /// Tokens, factory, router, quoter and an empty X/Y pair at price 1.
    pub fn new() -> Self {
        Self::with_active_id(ID_ONE)
    }

    pub fn with_active_id(active_id: u32) -> Self {
        Self::without_pair().and_pair(active_id)
    }

    /// Like `new`, but the tokens tell registered contracts about every payment.
    pub fn with_talkative_tokens() -> Self {
        Self::with_tokens(tokens::talkative).and_pair(ID_ONE)
    }

    fn and_pair(self, active_id: u32) -> Self {
        let mut world = self;
        let (token_x, token_y) = (world.token_x.clone(), world.token_y.clone());
        world.pair = world
            .create_pair(&token_x, &token_y, active_id, DEFAULT_BIN_STEP)
            .unwrap();
        world
    }

    pub fn without_pair() -> Self {
        Self::with_tokens(tokens::plain)
    }

    fn with_tokens(token: fn() -> BoxedContract) -> Self {
        let mut app = App::default();
        app.set_block(BlockInfo {
            height: 1,
            time: Timestamp::from_seconds(START_TIME),
            chain_id: "secret-4".to_string(),
            random: Some(Binary::from(vec![7u8; 32])),
        });

        let admin = addr("admin");
        let fee_recipient = addr("fee_recipient");
        let token_x = init_token(&mut app, &admin, "XXX", token());
        let token_y = init_token(&mut app, &admin, "YYY", token());
        let token_z = init_token(&mut app, &admin, "ZZZ", token());
        let factory = compat::init_factory(&mut app, &admin, &fee_recipient);

        let router_code = app.store_code(compat::router());
        let router = app
            .instantiate_contract(
                router_code,
                admin.clone(),
                &lb_router::InstantiateMsg {
                    factory: factory.clone(),
                },
                &[],
                "router",
                None,
            )
            .unwrap();
        let quoter = compat::init_quoter(&mut app, &admin, &factory, &router);

        let mut world = World {
            app,
            admin,
            fee_recipient,
            factory: factory.clone(),
            router,
            quoter,
            token_x,
            token_y,
            token_z,
            pair: factory,
        };

        world.set_preset(DEFAULT_BIN_STEP, false).unwrap();
        for token in [
            world.token_x.clone(),
            world.token_y.clone(),
            world.token_z.clone(),
        ] {
            let msg = lb_factory::ExecuteMsg::AddQuoteAsset {
                asset: token.clone().into(),
            };
            world.exec_factory(&world.admin.clone(), &msg).unwrap();
        }
        world
    }

    pub fn exec<T: Serialize + std::fmt::Debug>(
        &mut self,
        sender: &Addr,
        contract: &ContractInfo,
        msg: &T,
    ) -> AnyResult<AppResponse> {
        // keep only what the failing contract said, not the messages that led there
        self.app
            .execute_contract(sender.clone(), contract, msg, &[])
            .map_err(|err| anyhow::anyhow!(root(err)))
    }

    /// Like `exec`, but with a coin attached.
    pub fn exec_with_coin<T: Serialize + std::fmt::Debug>(
        &mut self,
        sender: &Addr,
        contract: &ContractInfo,
        msg: &T,
    ) -> AnyResult<AppResponse> {
        let coins = vec![Coin::new(5, "uscrt")];
        self.app.init_modules(|router, _, storage| {
            router
                .bank
                .init_balance(storage, sender, coins.clone())
                .unwrap()
        });
        self.app
            .execute_contract(sender.clone(), contract, msg, &coins)
            .map_err(|err| anyhow::anyhow!(root(err)))
    }

    /// The message that a query failed with.
    pub fn query_error(&self, contract: &ContractInfo, msg: &impl Serialize) -> String {
        self.query::<IgnoredAny>(contract, msg)
            .expect_err("the query should have failed")
            .to_string()
    }

    pub fn exec_factory(
        &mut self,
        sender: &Addr,
        msg: &lb_factory::ExecuteMsg,
    ) -> AnyResult<AppResponse> {
        let factory = self.factory.clone();
        self.exec(sender, &factory, msg)
    }

    pub fn exec_pair(
        &mut self,
        sender: &Addr,
        msg: &lb_pair::ExecuteMsg,
    ) -> AnyResult<AppResponse> {
        let pair = self.pair.clone();
        self.exec(sender, &pair, msg)
    }

    pub fn exec_router(
        &mut self,
        sender: &Addr,
        msg: &lb_router::ExecuteMsg,
    ) -> AnyResult<AppResponse> {
        let router = self.router.clone();
        self.exec(sender, &router, msg)
    }

    pub fn query<R: DeserializeOwned>(
        &self,
        contract: &ContractInfo,
        msg: &impl Serialize,
    ) -> StdResult<R> {
        self.app
            .wrap()
            .query_wasm_smart(&contract.code_hash, &contract.address, msg)
    }

    pub fn query_pair<R: DeserializeOwned>(&self, msg: &lb_pair::QueryMsg) -> R {
        self.query(&self.pair, msg).unwrap()
    }

    pub fn query_factory<R: DeserializeOwned>(&self, msg: &lb_factory::QueryMsg) -> StdResult<R> {
        self.query(&self.factory, msg)
    }

    pub fn set_preset(&mut self, bin_step: u16, is_open: bool) -> AnyResult<AppResponse> {
        let msg = lb_factory::ExecuteMsg::SetPreset {
            bin_step,
            base_factor: DEFAULT_BASE_FACTOR,
            filter_period: DEFAULT_FILTER_PERIOD,
            decay_period: DEFAULT_DECAY_PERIOD,
            reduction_factor: DEFAULT_REDUCTION_FACTOR,
            variable_fee_control: DEFAULT_VARIABLE_FEE_CONTROL,
            protocol_share: DEFAULT_PROTOCOL_SHARE,
            max_volatility_accumulator: DEFAULT_MAX_VOLATILITY_ACCUMULATOR,
            is_open,
        };
        self.exec_factory(&self.admin.clone(), &msg)
    }

    pub fn create_pair(
        &mut self,
        token_x: &ContractInfo,
        token_y: &ContractInfo,
        active_id: u32,
        bin_step: u16,
    ) -> AnyResult<ContractInfo> {
        let msg = compat::create_lb_pair_msg(
            token_x.clone().into(),
            token_y.clone().into(),
            active_id,
            bin_step,
        );
        self.exec_factory(&self.admin.clone(), &msg)?;
        Ok(self.pair_info(token_x, token_y, bin_step)?.lb_pair.contract)
    }

    pub fn pair_info(
        &self,
        token_x: &ContractInfo,
        token_y: &ContractInfo,
        bin_step: u16,
    ) -> StdResult<lb_factory::LbPairInformation> {
        self.query_factory::<lb_factory::LbPairInformationResponse>(
            &lb_factory::QueryMsg::GetLbPairInformation {
                token_x: token_x.clone().into(),
                token_y: token_y.clone().into(),
                bin_step,
            },
        )
        .map(|response| response.lb_pair_information)
    }

    // ---- tokens ----

    /// The tokens with these letters, like "xyz". Every world has its own addresses.
    pub fn tokens(&self, letters: &str) -> Vec<ContractInfo> {
        letters
            .chars()
            .map(|letter| match letter {
                'x' => self.token_x.clone(),
                'y' => self.token_y.clone(),
                'z' => self.token_z.clone(),
                _ => panic!("no token {letter}"),
            })
            .collect()
    }

    pub fn fund(&mut self, user: &Addr, token: &ContractInfo, amount: u128) {
        let admin = self.admin.clone();
        self.exec(
            &admin,
            token,
            &snip20::ExecuteMsg::Mint {
                recipient: user.to_string(),
                amount: Uint128::new(amount),
                memo: None,
                padding: None,
            },
        )
        .unwrap();
    }

    pub fn balance(&mut self, user: &Addr, token: &ContractInfo) -> u128 {
        // setting a viewing key has no effect on balances, and lets the test look
        self.exec(
            user,
            token,
            &snip20::ExecuteMsg::SetViewingKey {
                key: "test".to_string(),
                padding: None,
            },
        )
        .unwrap();
        match self
            .query::<snip20::QueryAnswer>(
                token,
                &snip20::QueryMsg::Balance {
                    address: user.to_string(),
                    key: "test".to_string(),
                },
            )
            .unwrap()
        {
            snip20::QueryAnswer::Balance { amount } => amount.u128(),
            other => panic!("unexpected answer {other:?}"),
        }
    }

    pub fn transfer(&mut self, from: &Addr, to: &Addr, token: &ContractInfo, amount: u128) {
        if amount > 0 {
            self.exec(
                from,
                token,
                &snip20::ExecuteMsg::Transfer {
                    recipient: to.to_string(),
                    amount: Uint128::new(amount),
                    memo: None,
                    padding: None,
                },
            )
            .unwrap();
        }
    }

    pub fn send(
        &mut self,
        from: &Addr,
        to: &ContractInfo,
        token: &ContractInfo,
        amount: u128,
        msg: Binary,
    ) -> AnyResult<AppResponse> {
        self.exec(
            from,
            token,
            &snip20::ExecuteMsg::Send {
                recipient: to.address.to_string(),
                recipient_code_hash: Some(to.code_hash.clone()),
                amount: Uint128::new(amount),
                msg: Some(msg),
                memo: None,
                padding: None,
            },
        )
    }

    pub fn allow(&mut self, owner: &Addr, spender: &Addr, token: &ContractInfo, amount: u128) {
        self.exec(
            owner,
            token,
            &snip20::ExecuteMsg::IncreaseAllowance {
                spender: spender.to_string(),
                amount: Uint128::new(amount),
                expiration: None,
                padding: None,
            },
        )
        .unwrap();
    }

    // ---- pair ----

    /// Fund `user`, pay the pair and mint LP tokens to `to`, in one message each.
    pub fn deposit(
        &mut self,
        user: &Addr,
        to: &Addr,
        amount_x: u128,
        amount_y: u128,
        configs: Vec<LiquidityConfigurations>,
    ) -> AnyResult<AppResponse> {
        self.pay_pair(user, amount_x, amount_y);
        self.exec_pair(
            user,
            &lb_pair::ExecuteMsg::Mint {
                to: to.to_string(),
                liquidity_configs: configs,
                refund_to: to.to_string(),
            },
        )
    }

    pub fn pay_pair(&mut self, user: &Addr, amount_x: u128, amount_y: u128) {
        let (x, y, pair) = (
            self.token_x.clone(),
            self.token_y.clone(),
            self.pair.address.clone(),
        );
        for (token, amount) in [(x, amount_x), (y, amount_y)] {
            if amount > 0 {
                self.fund(user, &token, amount);
                self.transfer(user, &pair, &token, amount);
            }
        }
    }

    pub fn swap(
        &mut self,
        user: &Addr,
        swap_for_y: bool,
        amount_in: u128,
    ) -> AnyResult<AppResponse> {
        if swap_for_y {
            self.pay_pair(user, amount_in, 0);
        } else {
            self.pay_pair(user, 0, amount_in);
        }
        self.exec_pair(
            user,
            &lb_pair::ExecuteMsg::Swap {
                swap_for_y,
                to: user.to_string(),
            },
        )
    }

    pub fn burn(
        &mut self,
        sender: &Addr,
        from: &Addr,
        to: &Addr,
        ids: Vec<u32>,
        amounts_to_burn: Vec<Uint256>,
    ) -> AnyResult<AppResponse> {
        self.exec_pair(
            sender,
            &lb_pair::ExecuteMsg::Burn {
                from: from.to_string(),
                to: to.to_string(),
                ids,
                amounts_to_burn,
            },
        )
    }

    pub fn lp_balance(&mut self, user: &Addr, id: u32) -> Uint256 {
        let pair = self.pair.clone();
        compat::lp_balance(self, &pair, user, id)
    }

    pub fn total_supply(&self, id: u32) -> Uint256 {
        self.query_pair(&lb_pair::QueryMsg::TotalSupply { id })
    }

    pub fn active_id(&self) -> u32 {
        self.query_pair::<lb_pair::ActiveIdResponse>(&lb_pair::QueryMsg::GetActiveId {})
            .active_id
    }

    pub fn bin(&self, id: u32) -> (u128, u128) {
        let bin = self.query_pair::<lb_pair::BinResponse>(&lb_pair::QueryMsg::GetBin { id });
        (bin.bin_reserve_x.u128(), bin.bin_reserve_y.u128())
    }

    /// What liquidity providers own in total.
    pub fn reserves(&self) -> (u128, u128) {
        let reserves =
            self.query_pair::<lb_pair::ReservesResponse>(&lb_pair::QueryMsg::GetReserves {});
        (reserves.reserve_x.u128(), reserves.reserve_y.u128())
    }

    pub fn protocol_fees(&self) -> (u128, u128) {
        compat::protocol_fees(self)
    }

    /// Token balances of the pair, looked up without changing the pair's own viewing key.
    pub fn pair_balances(&mut self) -> (u128, u128) {
        let supply = |world: &World, token: &ContractInfo| match world
            .query::<snip20::QueryAnswer>(token, &snip20::QueryMsg::TokenInfo {})
            .unwrap()
        {
            snip20::QueryAnswer::TokenInfo { total_supply, .. } => total_supply.unwrap().u128(),
            other => panic!("unexpected answer {other:?}"),
        };
        let holders = self.holders();
        let (x, y) = (self.token_x.clone(), self.token_y.clone());
        let mut totals = (supply(self, &x), supply(self, &y));
        for holder in holders {
            totals.0 -= self.balance(&holder, &x);
            totals.1 -= self.balance(&holder, &y);
        }
        totals
    }

    /// Every address that a test may give tokens to, apart from the pair.
    fn holders(&self) -> Vec<Addr> {
        let mut holders: Vec<Addr> = ["alice", "bob", "carol", "mallory", "admin", "fee_recipient"]
            .iter()
            .map(|name| addr(name))
            .collect();
        holders.push(self.router.address.clone());
        holders.extend(crate::attacker::ATTACKERS.with(|list| list.borrow().clone()));
        holders
    }

    /// The pair holds what it owes: all bins plus uncollected protocol fees.
    #[track_caller]
    pub fn assert_solvent(&mut self, ids: impl IntoIterator<Item = u32>) {
        let mut bins = (0u128, 0u128);
        for id in ids {
            let (x, y) = self.bin(id);
            bins = (bins.0 + x, bins.1 + y);
        }
        let reserves = self.reserves();
        assert_eq!(bins, reserves, "the bins do not add up to the reserves");

        let fees = self.protocol_fees();
        let owed = (reserves.0 + fees.0, reserves.1 + fees.1);
        let held = self.pair_balances();
        assert!(
            held.0 >= owed.0 && held.1 >= owed.1,
            "the pair holds {held:?} but owes {owed:?}"
        );
    }

    pub fn advance_time(&mut self, seconds: u64) {
        let mut block = self.app.block_info();
        block.height += 1;
        block.time = block.time.plus_seconds(seconds);
        self.app.set_block(block);
    }
}

fn init_token(app: &mut App, admin: &Addr, symbol: &str, contract: BoxedContract) -> ContractInfo {
    let msg = snip20::InstantiateMsg {
        name: symbol.to_string(),
        admin: Some(admin.to_string()),
        symbol: symbol.to_string(),
        decimals: 6,
        initial_balances: None,
        prng_seed: to_binary("seed").unwrap(),
        query_auth: None,
        config: Some(snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    };
    let code = app.store_code(contract);
    let info = app
        .instantiate_contract(code, admin.clone(), &msg, &[], symbol, None)
        .unwrap();
    app.execute_contract(
        admin.clone(),
        &info,
        &snip20::ExecuteMsg::AddMinters {
            minters: vec![admin.to_string()],
            padding: None,
        },
        &[],
    )
    .unwrap();
    info
}

pub fn token(contract: &ContractInfo) -> TokenType {
    contract.clone().into()
}

/// One bin holding `share_x` and `share_y` percent of the deposited tokens.
pub fn config(id: u32, share_x: u64, share_y: u64) -> LiquidityConfigurations {
    let percent = PRECISION / 100;
    LiquidityConfigurations::new(share_x * percent, share_y * percent, id).unwrap()
}

/// Spread X evenly over `n` bins from the active one up, and Y over `n` bins from it down.
pub fn spread(active_id: u32, n: u32) -> Vec<LiquidityConfigurations> {
    let share = PRECISION / n as u64;
    (active_id + 1 - n..active_id + n)
        .map(|id| {
            let x = if id >= active_id { share } else { 0 };
            let y = if id <= active_id { share } else { 0 };
            LiquidityConfigurations::new(x, y, id).unwrap()
        })
        .collect()
}

pub fn decode(amounts: &Bytes32) -> (u128, u128) {
    use liquidity_book::libraries::PackedUint128Math;
    amounts.decode()
}

pub fn wrap<T1, T2, T3, E1, E2, E3>(
    execute: fn(
        cosmwasm_std::DepsMut,
        cosmwasm_std::Env,
        cosmwasm_std::MessageInfo,
        T1,
    ) -> Result<cosmwasm_std::Response, E1>,
    instantiate: fn(
        cosmwasm_std::DepsMut,
        cosmwasm_std::Env,
        cosmwasm_std::MessageInfo,
        T2,
    ) -> Result<cosmwasm_std::Response, E2>,
    query: fn(cosmwasm_std::Deps, cosmwasm_std::Env, T3) -> Result<Binary, E3>,
) -> ContractWrapper<T1, T2, T3, E1, E2, E3>
where
    T1: DeserializeOwned + std::fmt::Debug + 'static,
    T2: DeserializeOwned + std::fmt::Debug + 'static,
    T3: DeserializeOwned + std::fmt::Debug + 'static,
    E1: std::fmt::Display + std::fmt::Debug + Send + Sync + 'static,
    E2: std::fmt::Display + std::fmt::Debug + Send + Sync + 'static,
    E3: std::fmt::Display + std::fmt::Debug + Send + Sync + 'static,
{
    ContractWrapper::new_with_empty(execute, instantiate, query)
}

/// Give a contract the reply data that it gets on the real chain.
///
/// The simulator passes on the protobuf message around the data that a called contract returned.
/// On Secret Network that message is removed first (`DispatchSubmessages` in `x/compute`), and the
/// enclave hands over exactly the bytes that the called contract set.
pub fn as_on_chain(mut reply: Reply) -> Reply {
    if let SubMsgResult::Ok(response) = &mut reply.result {
        if let Some(data) = response.data.take() {
            response.data = Some(unwrap_execute_response(data.as_slice()).into());
        }
    }
    reply
}

/// Field 1 of `MsgExecuteContractResponse`: a tag byte, the length as a varint, then the bytes.
fn unwrap_execute_response(encoded: &[u8]) -> Vec<u8> {
    if encoded.is_empty() {
        return vec![];
    }
    assert_eq!(encoded[0], 0x0a, "not the answer to an execute message");
    let (mut len, mut shift, mut at) = (0usize, 0, 1);
    loop {
        let byte = encoded[at];
        len |= usize::from(byte & 0x7f) << shift;
        (shift, at) = (shift + 7, at + 1);
        if byte & 0x80 == 0 {
            break;
        }
    }
    assert_eq!(encoded.len(), at + len);
    encoded[at..].to_vec()
}

pub type BoxedContract = Box<dyn Contract<Empty>>;
