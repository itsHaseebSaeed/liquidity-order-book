//! Runs the contracts in `./code` on a local Secret Network chain, from the first pair to the last
//! withdrawal, and prints the gas of every step.
//!
//! The tests in `./tests` simulate the chain. What only a chain can show is here: messages between
//! contracts (code hashes, replies inside of replies), encryption, signatures of permits, the
//! wasm code itself, migration of a token, and gas.
//!
//! ```sh
//! make start-server # in another console
//! make test-local
//! ```

#[allow(dead_code)]
#[path = "../../account.rs"]
mod account;
mod chain;
#[allow(dead_code)]
#[path = "../../support/mod.rs"]
mod support;

use account::Account;
use chain::{Chain, Done, User};
use color_eyre::{
    eyre::{bail, ensure, WrapErr},
    Result,
};
use cosmwasm_std::{to_binary, Binary, ContractInfo, Uint128, Uint256, Uint64};
use liquidity_book::{
    core::{RawContract, TokenType},
    interfaces::{lb_factory, lb_hooks, lb_pair, lb_quoter, lb_router, lb_token},
    libraries::{
        hooks::{HooksParameters, ALL_FLAGS},
        math::uint256_to_u256::ConvertUint256,
        PriceHelper,
    },
};
use secret_toolkit_snip20::{AuthenticatedQueryResponse, HandleMsg as TokenMsg};
use serde::Serialize;
use std::{env, fs, process::Command, time::Duration};
use support::snip20;

const ID_ONE: u32 = 1 << 23;
const BIN_STEP: u16 = 10;
const KEY: &str = "a viewing key for tests";
const START_BALANCE: u128 = 1_000_000_000_000_000;
/// One token with 6 decimals.
const ONE: u128 = 1_000_000;
const NEVER: Uint64 = Uint64::MAX;
/// The gas limit of a block on the main network is 5,000,000 (December 2026).
const GAS: u64 = 5_000_000;

struct World {
    chain: Chain,
    /// Owns the factory and gets the protocol fees.
    owner: User,
    /// Deposits.
    lp: User,
    /// Swaps.
    trader: User,
    /// Tries what is not allowed.
    stranger: User,
    x: ContractInfo,
    y: ContractInfo,
    z: ContractInfo,
    factory: ContractInfo,
    router: ContractInfo,
    quoter: ContractInfo,
    hooks_code: (u64, String),
    new_token_code: (u64, String),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    color_eyre::install()?;
    let url = env::var("GRPC_URL").unwrap_or_else(|_| "http://localhost:9090".to_string());
    let mut world = World::deploy(&url).await?;

    let pair = world.create_pair(&world.x, &world.y).await?;
    let other = world.create_pair(&world.z, &world.y).await?;
    world.deposit(&pair, "", 5).await?;
    world.deposit(&other, " (second pair)", 5).await?;
    world.read_balances(&pair).await?;
    world.compare_math(&pair).await?;
    world.swap().await?;
    world.refuse_strangers(&pair).await?;
    world.read_the_oracle(&pair).await?;
    world.use_hooks(&pair).await?;
    world.pause(&pair).await?;
    world.replace_a_token(&pair).await?;
    world.withdraw_everything(&pair).await?;
    world.measure(&other).await?;

    println!("\nEverything worked.");
    Ok(())
}

impl World {
    async fn deploy(url: &str) -> Result<Self> {
        section("Upload and set up");
        let chain = Chain::connect(url).await?;
        let owner = chain.user(Account::a());
        let lp = chain.user(Account::b());
        let trader = chain.user(Account::c());
        let stranger = chain.user(Account::d());

        let mut codes = vec![];
        for path in [
            "script/lb_deployer/code/snip20.wasm.gz",
            "script/lb_deployer/code/snip25-amber.wasm.gz",
            "code/lb_factory.wasm.gz",
            "code/lb_pair.wasm.gz",
            "code/lb_router.wasm.gz",
            "code/lb_quoter.wasm.gz",
            "code/lb_base_hooks.wasm.gz",
        ] {
            let wasm = fs::read(path).wrap_err(path)?;
            let (id, hash, gas) = chain.store(&owner, wasm).await.wrap_err(path)?;
            passed(&format!("store {path}"), Some(gas));
            codes.push((id, hash));
        }
        let [snip20, snip25, factory, pair, router, quoter, hooks_code] =
            codes.try_into().expect("seven codes");

        // The same token with a few more bytes that mean nothing, so it has another code hash.
        let packed = Command::new("sh")
            .args([
                "-c",
                "(gunzip -c $0; printf '\\000\\005\\004test') | gzip -9n",
            ])
            .arg("script/lb_deployer/code/snip25-amber.wasm.gz")
            .output()?;
        ensure!(packed.status.success(), "gzip failed");
        let wasm = packed.stdout;
        let (id, hash, _) = chain.store(&owner, wasm).await.wrap_err("new token")?;
        ensure!(hash != snip25.1, "the new token has the old code hash");
        let new_token_code = (id, hash);

        let token = |symbol: &str| snip20::InstantiateMsg {
            name: format!("Test {symbol}"),
            admin: None,
            symbol: symbol.to_string(),
            decimals: 6,
            initial_balances: Some(
                [&owner, &lp, &trader, &stranger]
                    .map(|user| snip20::InitialBalance {
                        address: user.addr().to_string(),
                        amount: START_BALANCE.into(),
                    })
                    .to_vec(),
            ),
            prng_seed: Binary::from(b"seed"),
            config: None,
            supported_denoms: None,
        };
        let by = |code: &(u64, String)| code.clone();
        let (snip20, snip25) = (by(&snip20), by(&snip25));
        let (x, _) = chain
            .instantiate(&owner, (snip25.0, &snip25.1), &token("TKNX"), true)
            .await?;
        let (y, _) = chain
            .instantiate(&owner, (snip20.0, &snip20.1), &token("TKNY"), false)
            .await?;
        let (z, _) = chain
            .instantiate(&owner, (snip25.0, &snip25.1), &token("TKNZ"), true)
            .await?;

        let msg = lb_factory::InstantiateMsg {
            owner: Some(owner.addr().to_string()),
            fee_recipient: owner.addr().to_string(),
        };
        let (factory, gas) = chain
            .instantiate(&owner, (factory.0, &factory.1), &msg, false)
            .await?;
        passed("create the factory", Some(gas));
        let msg = lb_router::InstantiateMsg {
            factory: factory.clone(),
        };
        let (router, gas) = chain
            .instantiate(&owner, (router.0, &router.1), &msg, false)
            .await?;
        passed("create the router", Some(gas));
        let msg = lb_quoter::InstantiateMsg {
            factory_v2_2: raw(&factory),
            router_v2_2: raw(&router),
        };
        let (quoter, gas) = chain
            .instantiate(&owner, (quoter.0, &quoter.1), &msg, false)
            .await?;
        passed("create the quoter", Some(gas));

        let world = Self {
            chain,
            owner,
            lp,
            trader,
            stranger,
            x,
            y,
            z,
            factory,
            router,
            quoter,
            hooks_code,
            new_token_code,
        };

        for user in [&world.owner, &world.lp, &world.trader, &world.stranger] {
            for token in [&world.x, &world.y, &world.z] {
                let msg = TokenMsg::SetViewingKey {
                    key: KEY.to_string(),
                    padding: None,
                };
                world.chain.execute(user, token, &msg, GAS).await?;
                let msg = TokenMsg::IncreaseAllowance {
                    spender: world.router.address.to_string(),
                    amount: START_BALANCE.into(),
                    expiration: None,
                    padding: None,
                };
                world.chain.execute(user, token, &msg, GAS).await?;
            }
        }

        let preset = lb_factory::ExecuteMsg::SetPreset {
            bin_step: BIN_STEP,
            base_factor: 5_000,
            filter_period: 30,
            decay_period: 600,
            reduction_factor: 5_000,
            variable_fee_control: 40_000,
            protocol_share: 1_000,
            max_volatility_accumulator: 350_000,
            is_open: true,
        };
        let factory = &world.factory;
        world
            .refused(
                &world.stranger,
                factory,
                &preset,
                "Only the owner can do that!",
                "a stranger cannot change the presets",
            )
            .await?;
        let implementation = lb_factory::ExecuteMsg::SetLbPairImplementation {
            implementation: lb_factory::Implementation {
                id: pair.0,
                code_hash: pair.1,
            },
        };
        let quote_asset = lb_factory::ExecuteMsg::AddQuoteAsset {
            asset: world.y.clone().into(),
        };
        world
            .ok(&world.owner, factory, &implementation, "set the pair code")
            .await?;
        world
            .ok(&world.owner, factory, &preset, "set a preset")
            .await?;
        world
            .ok(&world.owner, factory, &quote_asset, "add a quote asset")
            .await?;
        Ok(world)
    }

    /// The router asks the factory, which creates the pair. The pair asks for a viewing key at both
    /// tokens. Then the answer goes back through two replies.
    async fn create_pair(
        &self,
        token_x: &ContractInfo,
        token_y: &ContractInfo,
    ) -> Result<ContractInfo> {
        section("Create a pair");
        let msg = lb_router::ExecuteMsg::CreateLbPair {
            token_x: token_x.clone().into(),
            token_y: token_y.clone().into(),
            active_id: ID_ONE,
            bin_step: BIN_STEP,
        };
        let done = self
            .ok(&self.trader, &self.router, &msg, "create a pair")
            .await?;
        let answer: lb_router::CreateLbPairResponse = done.json()?;
        let query = lb_factory::QueryMsg::GetLbPairInformation {
            token_x: token_y.clone().into(),
            token_y: token_x.clone().into(),
            bin_step: BIN_STEP,
        };
        let known: lb_factory::LbPairInformationResponse =
            self.query(&self.factory, &query).await?;
        ensure!(known.lb_pair_information.lb_pair == answer.lb_pair);
        let pair = answer.lb_pair.contract;

        let label = self.chain.label(&pair).await?;
        let (_, random) = label.rsplit_once('-').unwrap_or_default();
        ensure!(
            random.len() == 16 && u64::from_str_radix(random, 16)? > 1 << 32,
            "label {label}"
        );
        passed("its label ends with a random number", None);

        self.refused(
            &self.trader,
            &self.router,
            &msg,
            "already exists!",
            "the same pair cannot be created twice",
        )
        .await?;
        Ok(pair)
    }

    /// Puts 1,000 of each token into `2 * side + 1` bins.
    async fn deposit(&self, pair: &ContractInfo, note: &str, side: i64) -> Result<Done> {
        if side == 5 {
            section(&format!("Deposit{note}"));
        }
        let [token_x, token_y] = self.tokens_of(pair).await?;
        let before = self.balances(&self.lp, &token_x, &token_y).await?;
        let held = self.held(pair).await?;
        let (count, amount) = ((2 * side + 1) as usize, 1_000 * ONE);
        // the active bin gets a part of both tokens, the others get one token
        let share = 1_000_000_000_000_000_000 / (side as u64 + 1);
        let part = |used: bool| Uint64::new(if used { share } else { 0 });
        let msg = lb_router::ExecuteMsg::AddLiquidity {
            liquidity_parameters: lb_router::LiquidityParameters {
                token_x: token_x.clone().into(),
                token_y: token_y.clone().into(),
                bin_step: BIN_STEP,
                amount_x: amount.into(),
                amount_y: amount.into(),
                amount_x_min: (amount * 9 / 10).into(),
                amount_y_min: (amount * 9 / 10).into(),
                active_id_desired: ID_ONE,
                id_slippage: 100,
                delta_ids: (-side..=side).collect(),
                distribution_x: (-side..=side).map(|delta| part(delta >= 0)).collect(),
                distribution_y: (-side..=side).map(|delta| part(delta <= 0)).collect(),
                to: self.lp.addr().to_string(),
                refund_to: self.lp.addr().to_string(),
                deadline: NEVER,
            },
        };
        let step = format!("deposit into {count} bins{note}");
        let done = self.ok(&self.lp, &self.router, &msg, &step).await?;

        let answer: lb_router::AddLiquidityResponse = done.json()?;
        let after = self.balances(&self.lp, &token_x, &token_y).await?;
        ensure!(answer.liquidity_minted.len() == count);
        ensure!(answer
            .liquidity_minted
            .iter()
            .all(|minted| !minted.is_zero()));
        ensure!(before.0 - after.0 == answer.amount_x_added.u128());
        ensure!(before.1 - after.1 == answer.amount_y_added.u128());
        ensure!(answer.amount_x_added + answer.amount_x_left == Uint128::new(amount));
        ensure!(answer.amount_y_added + answer.amount_y_left == Uint128::new(amount));
        let now = self.held(pair).await?;
        ensure!(now.0 - held.0 == before.0 - after.0 && now.1 - held.1 == before.1 - after.1);
        Ok(done)
    }

    async fn read_balances(&self, pair: &ContractInfo) -> Result<()> {
        section("Read LP balances");
        let msg = |entropy: &str| lb_pair::ExecuteMsg::CreateViewingKey {
            entropy: entropy.to_string(),
            padding: None,
        };
        let key = |done: &Done| -> Result<String> {
            let lb_token::ExecuteAnswer::CreateViewingKey { key } = done.json()?;
            Ok(key)
        };
        let done = self
            .ok(&self.lp, pair, &msg("same"), "create a viewing key")
            .await?;
        let old_key = key(&done)?;
        let new_key = key(&self
            .chain
            .execute(&self.lp, pair, &msg("same"), GAS)
            .await?)?;
        ensure!(old_key != new_key, "the same key twice");
        passed("a second key with the same entropy is another key", None);

        let account = self.lp.addr().to_string();
        let query = |key: &str| lb_pair::QueryMsg::UserBalances {
            account: account.clone(),
            key: key.to_string(),
            page: None,
            page_size: Some(100),
        };
        let answer: lb_token::UserBalancesResponse = self.query(pair, &query(&new_key)).await?;
        ensure!(answer.total == 11 && answer.balances.len() == 11);
        for balance in &answer.balances {
            let query = lb_pair::QueryMsg::TotalSupply { id: balance.id };
            let supply: Uint256 = self.query(pair, &query).await?;
            ensure!(supply == balance.balance, "bin {}", balance.id);
        }
        passed("the owner of the key sees 11 balances", None);
        for key in [&old_key, "wrong", ""] {
            self.query_refused(pair, &query(key), "Wrong viewing key")
                .await?;
        }
        passed("old and wrong keys are refused", None);

        let permit = self.permit(&self.lp, pair, "secretdev-1");
        let with_permit = |permit| lb_pair::QueryMsg::WithPermit {
            permit,
            query: lb_token::QueryWithPermit::BalanceOf { id: ID_ONE },
        };
        let balance: Uint256 = self.query(pair, &with_permit(permit.clone())).await?;
        let expected = answer.balances.iter().find(|b| b.id == ID_ONE);
        ensure!(Some(balance) == expected.map(|b| b.balance));
        passed("a signed permit shows the same balance", None);

        let mut forged = permit.clone();
        forged.signature = self.permit(&self.stranger, pair, "secretdev-1").signature;
        forged.params.permit_name = "forged".to_string();
        self.query_refused(pair, &with_permit(forged), "Failed to verify signatures")
            .await?;
        let revoke = lb_pair::ExecuteMsg::RevokePermit {
            permit_name: permit.params.permit_name.clone(),
            padding: None,
        };
        self.ok(&self.lp, pair, &revoke, "revoke the permit")
            .await?;
        self.query_refused(pair, &with_permit(permit), "was revoked")
            .await?;
        passed("forged and revoked permits are refused", None);
        Ok(())
    }

    /// The prices of the wasm code (32 bits) and of this program (64 bits) are the same.
    async fn compare_math(&self, pair: &ContractInfo) -> Result<()> {
        section("Compare the math");
        let far = [1, 100, 5_000, 20_000, 50_000, 88_000];
        let ids = far.iter().flat_map(|d| [ID_ONE - d, ID_ONE + d]);
        for id in ids.chain([ID_ONE]) {
            let query = lb_pair::QueryMsg::GetPriceFromId { id };
            let answer: lb_pair::PriceFromIdResponse = self.query(pair, &query).await?;
            let expected = PriceHelper::get_price_from_id(id, BIN_STEP)?;
            ensure!(answer.price.uint256_to_u256() == expected, "price of {id}");

            let query = lb_pair::QueryMsg::GetIdFromPrice {
                price: answer.price,
            };
            let answer: lb_pair::IdFromPriceResponse = self.query(pair, &query).await?;
            let expected = PriceHelper::get_id_from_price(expected, BIN_STEP)?;
            ensure!(answer.id == expected, "id of the price of {id}");
        }
        passed("13 prices, from very low to very high", None);
        self.query_refused(
            pair,
            &lb_pair::QueryMsg::GetPriceFromId { id: 1 },
            "PowUnderflow",
        )
        .await?;
        // This page number crashed the wasm code before, and only the wasm code.
        let query = lb_pair::QueryMsg::GetAllBins {
            id: None,
            page: Some(42_949_673),
            page_size: Some(100),
        };
        let answer: lb_pair::AllBinsResponse = self.query(pair, &query).await?;
        ensure!(answer.reserves.is_empty());
        passed("impossible prices and pages do not crash", None);
        Ok(())
    }

    async fn swap(&self) -> Result<()> {
        section("Swap");
        // 1. Exact input, paid with an allowance. Crosses a bin.
        let quote = lb_quoter::QueryMsg::FindBestPathFromAmountIn {
            route: vec![self.x.clone().into(), self.y.clone().into()],
            amount_in: (300 * ONE).into(),
        };
        let quote: lb_quoter::Quote = self.query(&self.quoter, &quote).await?;
        let exact_in = |tokens: &[&ContractInfo], amount_in: u128, min: u128, deadline| {
            lb_router::ExecuteMsg::SwapExactTokensForTokens {
                amount_in: amount_in.into(),
                amount_out_min: min.into(),
                path: path(tokens),
                to: self.trader.addr().to_string(),
                deadline,
            }
        };
        let quoted = quote.amounts[1].u128();
        let route = [&self.x, &self.y];
        let (router, trader) = (&self.router, &self.trader);
        self.refused(
            trader,
            router,
            &exact_in(&route, 300 * ONE, quoted + 1, NEVER),
            "Insufficient amount out!",
            "a swap that gives less than the minimum",
        )
        .await?;
        self.refused(
            trader,
            router,
            &exact_in(&route, 300 * ONE, 0, Uint64::new(1)),
            "Deadline exceeded",
            "a swap that is too late",
        )
        .await?;
        let before = self.balances(trader, &self.x, &self.y).await?;
        let msg = exact_in(&route, 300 * ONE, quoted, NEVER);
        let done = self.ok(trader, router, &msg, "swap across a bin").await?;
        let answer: lb_router::SwapResponse = done.json()?;
        let after = self.balances(trader, &self.x, &self.y).await?;
        ensure!(answer.amount_out.u128() == quoted, "{answer:?}, {quoted}");
        ensure!(before.0 - after.0 == 300 * ONE && after.1 - before.1 == quoted);
        passed("it gives exactly what the quoter said", None);
        self.nobody_is_named(&done)?;
        self.assert_solvent().await?;

        // 2. The same, paid by sending the tokens. The token knows the code hash of the router,
        // because the router registered itself when the pair was created.
        let msg = exact_in(&[&self.y, &self.x], 100 * ONE, 0, NEVER);
        let done = self
            .send_to_router(
                &self.y,
                100 * ONE,
                &msg,
                "swap back, paid by sending the tokens",
            )
            .await?;
        let last = self.balances(trader, &self.x, &self.y).await?;
        let answer: lb_router::SwapResponse = done;
        ensure!(after.1 - last.1 == 100 * ONE);
        ensure!(last.0 - after.0 == answer.amount_out.u128());

        // 3. Exact output with too much money: the rest comes back.
        let exact_out = |tokens: &[&ContractInfo], amount_out: u128, max: u128| {
            lb_router::ExecuteMsg::SwapTokensForExactTokens {
                amount_out: amount_out.into(),
                amount_in_max: max.into(),
                path: path(tokens),
                to: self.trader.addr().to_string(),
                deadline: NEVER,
            }
        };
        let msg = exact_out(&route, 50 * ONE, 80 * ONE);
        let answer = self
            .send_to_router(&self.x, 80 * ONE, &msg, "exact output, with a refund")
            .await?;
        let now = self.balances(trader, &self.x, &self.y).await?;
        ensure!(now.1 - last.1 == 50 * ONE);
        ensure!(last.0 - now.0 == answer.amount_in.u128() && answer.amount_in.u128() < 51 * ONE);

        // 4. Two pairs in one swap.
        let route = [&self.x, &self.y, &self.z];
        let quote = lb_quoter::QueryMsg::FindBestPathFromAmountOut {
            route: route.iter().map(|&token| token.clone().into()).collect(),
            amount_out: (20 * ONE).into(),
        };
        let quote: lb_quoter::Quote = self.query(&self.quoter, &quote).await?;
        let before = self.balances(trader, &self.x, &self.z).await?;
        let msg = exact_out(&route, 20 * ONE, quote.amounts[0].u128());
        self.ok(trader, router, &msg, "exact output through two pairs")
            .await?;
        let after = self.balances(trader, &self.x, &self.z).await?;
        ensure!(after.1 - before.1 == 20 * ONE);
        ensure!(before.0 - after.0 <= quote.amounts[0].u128());
        let msg = exact_in(&route, 20 * ONE, 19 * ONE, NEVER);
        self.ok(trader, router, &msg, "exact input through two pairs")
            .await?;
        ensure!(self.balance_of_router().await? == (0, 0));
        passed("the router keeps nothing", None);
        self.assert_solvent().await
    }

    /// The worst bugs of the old code, tried on the chain.
    async fn refuse_strangers(&self, pair: &ContractInfo) -> Result<()> {
        section("Refuse strangers");
        let stranger = &self.stranger;
        let (lp, me) = (self.lp.addr().to_string(), stranger.addr().to_string());
        let (ids, amounts) = (vec![ID_ONE], vec![Uint256::from(1_000u32)]);
        let burn = lb_pair::ExecuteMsg::Burn {
            from: lp.clone(),
            to: me.clone(),
            ids: ids.clone(),
            amounts_to_burn: amounts.clone(),
        };
        let take = lb_pair::ExecuteMsg::BatchTransferFrom {
            from: lp,
            to: me.clone(),
            ids,
            amounts,
        };
        let approved = "Spender not approved!";
        self.refused(stranger, pair, &burn, approved, "burn somebody's liquidity")
            .await?;
        self.refused(stranger, pair, &take, approved, "take somebody's liquidity")
            .await?;

        let free = lb_pair::ExecuteMsg::Swap {
            swap_for_y: true,
            to: me.clone(),
        };
        let nothing = "Insufficient amount in!";
        self.refused(stranger, pair, &free, nothing, "swap without paying")
            .await?;
        let mint = lb_pair::ExecuteMsg::Mint {
            to: me.clone(),
            liquidity_configs: vec![],
            refund_to: me.clone(),
        };
        self.refused(stranger, pair, &mint, "Empty", "deposit nothing")
            .await?;
        let fees = lb_pair::ExecuteMsg::CollectProtocolFees {};
        let recipient = "Only the Protocol Fee Recipient";
        self.refused(stranger, pair, &fees, recipient, "collect the fees")
            .await?;

        // The trader gave the router an allowance. Pretend to be a token that got their money.
        let swap = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: (10 * ONE).into(),
            amount_out_min: Uint128::zero(),
            path: path(&[&self.x, &self.y]),
            to: me,
            deadline: NEVER,
        };
        let receive = lb_router::ExecuteMsg::Receive {
            sender: self.trader.addr(),
            from: self.trader.addr(),
            amount: (10 * ONE).into(),
            memo: None,
            msg: to_binary(&swap)?,
        };
        let payment = "The payment must come from the first token";
        self.refused(stranger, &self.router, &receive, payment, "a faked payment")
            .await?;
        let sweep = lb_router::ExecuteMsg::Sweep {
            token: self.x.clone().into(),
            to: stranger.addr().to_string(),
            amount: Uint128::MAX,
        };
        self.refused(
            stranger,
            &self.router,
            &sweep,
            "Not factory owner!",
            "sweep",
        )
        .await
    }

    async fn read_the_oracle(&self, pair: &ContractInfo) -> Result<()> {
        section("Oracle");
        let msg = lb_pair::ExecuteMsg::IncreaseOracleLength { new_length: 20 };
        self.ok(
            &self.stranger,
            pair,
            &msg,
            "increase the oracle to 20 samples",
        )
        .await?;
        let query = lb_pair::QueryMsg::GetOracleParameters {};
        let start: lb_pair::OracleParametersResponse = self.query(pair, &query).await?;
        let at = |lookup_timestamp| lb_pair::QueryMsg::GetOracleSampleAt { lookup_timestamp };
        self.query_refused(
            pair,
            &at(start.first_timestamp - 1),
            "Lookup timestamp too old",
        )
        .await?;
        passed("no history from before it was switched on", None);

        tokio::time::sleep(Duration::from_secs(3)).await;
        let msg = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: (10 * ONE).into(),
            amount_out_min: Uint128::zero(),
            path: path(&[&self.x, &self.y]),
            to: self.trader.addr().to_string(),
            deadline: NEVER,
        };
        self.ok(&self.trader, &self.router, &msg, "swap with the oracle on")
            .await?;
        let end: lb_pair::OracleParametersResponse = self.query(pair, &query).await?;
        ensure!(end.last_updated > start.last_updated);
        // The price does not change while nobody swaps, so the average is the current id.
        tokio::time::sleep(Duration::from_secs(4)).await;
        let first: lb_pair::OracleSampleAtResponse =
            self.query(pair, &at(end.last_updated)).await?;
        let last: lb_pair::OracleSampleAtResponse =
            self.query(pair, &at(end.last_updated + 3)).await?;
        let sum = last.sample.cumulative_id - first.sample.cumulative_id;
        ensure!(sum == 3 * u64::from(self.active_id(pair).await?), "{sum}");
        passed("the average price is right", None);
        Ok(())
    }

    /// Every action now has a call to the hooks contract before and after it, so the pair answers
    /// from inside of a reply, and the router reads that in its own reply.
    async fn use_hooks(&self, pair: &ContractInfo) -> Result<()> {
        section("Hooks");
        let msg = lb_hooks::InstantiateMsg {
            lb_pair: pair.clone(),
        };
        let code = (self.hooks_code.0, self.hooks_code.1.as_str());
        let (hooks, _) = self
            .chain
            .instantiate(&self.owner, code, &msg, false)
            .await?;
        let [token_x, token_y] = [&self.x, &self.y].map(|token| TokenType::from(token.clone()));
        let msg = lb_factory::ExecuteMsg::SetLbHooksParametersOnPair {
            token_x: token_x.clone(),
            token_y: token_y.clone(),
            bin_step: BIN_STEP,
            hooks_parameters: HooksParameters {
                address: hooks.address.to_string(),
                code_hash: hooks.code_hash.clone(),
                flags: ALL_FLAGS,
            },
            on_hooks_set_data: None,
        };
        let owner = "Only the owner can do that!";
        self.refused(&self.stranger, &self.factory, &msg, owner, "set hooks")
            .await?;
        self.ok(&self.owner, &self.factory, &msg, "set all hooks")
            .await?;
        let call = lb_hooks::ExecuteMsg::BeforeSwap {
            sender: self.stranger.addr().to_string(),
            to: self.stranger.addr().to_string(),
            swap_for_y: true,
            amounts_in: Default::default(),
        };
        let linked = "Only the linked LB pair can call the hooks!";
        self.refused(&self.stranger, &hooks, &call, linked, "call the hooks")
            .await?;

        let before = self.balances(&self.trader, &self.y, &self.x).await?;
        let msg = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: (150 * ONE).into(),
            amount_out_min: (140 * ONE).into(),
            path: path(&[&self.y, &self.x]),
            to: self.trader.addr().to_string(),
            deadline: NEVER,
        };
        let done = self
            .ok(&self.trader, &self.router, &msg, "swap with hooks")
            .await?;
        let answer: lb_router::SwapResponse = done.json()?;
        let after = self.balances(&self.trader, &self.y, &self.x).await?;
        ensure!(before.0 - after.0 == 150 * ONE);
        ensure!(after.1 - before.1 == answer.amount_out.u128());
        self.deposit(pair, " with hooks", 6).await?;

        let msg = lb_pair::ExecuteMsg::ApproveForAll {
            spender: self.router.address.to_string(),
            approved: true,
        };
        self.ok(&self.lp, pair, &msg, "approve the router").await?;
        self.withdraw(pair, 4, "withdraw a quarter with hooks")
            .await?;

        let msg = lb_factory::ExecuteMsg::RemoveLbHooksOnPair {
            token_x,
            token_y,
            bin_step: BIN_STEP,
        };
        self.ok(&self.owner, &self.factory, &msg, "remove the hooks")
            .await?;
        self.assert_solvent().await
    }

    async fn pause(&self, pair: &ContractInfo) -> Result<()> {
        section("Pause");
        let status = |contract_status| lb_pair::ExecuteMsg::SetContractStatus { contract_status };
        let freeze = status(lb_pair::ContractStatus::FreezeAll);
        let owner = "Only the owner of the Factory";
        self.refused(&self.stranger, pair, &freeze, owner, "freeze the pair")
            .await?;
        self.ok(&self.owner, pair, &freeze, "freeze the pair")
            .await?;
        let swap = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: ONE.into(),
            amount_out_min: Uint128::zero(),
            path: path(&[&self.x, &self.y]),
            to: self.trader.addr().to_string(),
            deadline: NEVER,
        };
        let blocked = "blocked by contract status";
        self.refused(
            &self.trader,
            &self.router,
            &swap,
            blocked,
            "swap while frozen",
        )
        .await?;
        let only_withdraw = status(lb_pair::ContractStatus::LpWithdrawOnly);
        self.ok(&self.owner, pair, &only_withdraw, "allow withdrawals only")
            .await?;
        self.refused(
            &self.trader,
            &self.router,
            &swap,
            blocked,
            "swap while closing",
        )
        .await?;
        self.withdraw(pair, 10, "withdraw a tenth while closing")
            .await?;
        let active = status(lb_pair::ContractStatus::Active);
        self.ok(&self.owner, pair, &active, "open the pair again")
            .await?;
        self.ok(&self.trader, &self.router, &swap, "swap again")
            .await?;
        Ok(())
    }

    /// The admin of token X replaces its code. That changes the code hash, which every message to
    /// the token must contain.
    async fn replace_a_token(&mut self, pair: &ContractInfo) -> Result<()> {
        section("Replace the code of a token");
        let code = (self.new_token_code.0, self.new_token_code.1.as_str());
        self.chain
            .migrate(
                &self.owner,
                &self.x,
                code,
                &serde_json::json!({ "migrate": {} }),
            )
            .await
            .wrap_err("migrate the token")?;
        passed("migrate token X", None);
        let burn = lb_pair::ExecuteMsg::Burn {
            from: self.lp.addr().to_string(),
            to: self.lp.addr().to_string(),
            ids: vec![ID_ONE + 5],
            amounts_to_burn: vec![Uint256::from(10_000_000_000_000_000_000_000u128)],
        };
        self.refused(
            &self.lp,
            pair,
            &burn,
            "Enclave: failed to validate",
            "withdraw token X with the old hash",
        )
        .await?;

        self.x.code_hash = code.1.to_string();
        let repair = lb_factory::ExecuteMsg::UpdateCodeHashesOnPair {
            token_x: self.x.clone().into(),
            token_y: self.y.clone().into(),
            bin_step: BIN_STEP,
        };
        let owner = "Only the owner can do that!";
        self.refused(&self.stranger, &self.factory, &repair, owner, "repair it")
            .await?;
        self.ok(
            &self.owner,
            &self.factory,
            &repair,
            "tell the pair the new hash",
        )
        .await?;
        self.withdraw(pair, 10, "withdraw a tenth").await?;
        let msg = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: (5 * ONE).into(),
            amount_out_min: (4 * ONE).into(),
            path: path(&[&self.x, &self.y]),
            to: self.trader.addr().to_string(),
            deadline: NEVER,
        };
        self.ok(&self.trader, &self.router, &msg, "swap the new token")
            .await?;
        self.assert_solvent().await
    }

    async fn withdraw_everything(&self, pair: &ContractInfo) -> Result<()> {
        section("Withdraw everything");
        self.withdraw(pair, 1, "withdraw the rest").await?;
        let query = lb_pair::QueryMsg::GetAllBins {
            id: None,
            page: None,
            page_size: Some(100),
        };
        let bins: lb_pair::AllBinsResponse = self.query(pair, &query).await?;
        ensure!(bins.reserves.is_empty(), "{bins:?}");
        passed("no bin has liquidity", None);

        let fees = self.protocol_fees(pair).await?;
        ensure!(fees.0 > 1 && fees.1 > 1, "{fees:?}");
        ensure!(self.held(pair).await? == fees, "more than the fees is left");
        let before = self.balances(&self.owner, &self.x, &self.y).await?;
        let msg = lb_pair::ExecuteMsg::CollectProtocolFees {};
        self.ok(&self.owner, pair, &msg, "collect the protocol fees")
            .await?;
        let after = self.balances(&self.owner, &self.x, &self.y).await?;
        ensure!((after.0 - before.0, after.1 - before.1) == (fees.0 - 1, fees.1 - 1));
        ensure!(self.held(pair).await? == (1, 1));
        passed("the pair has 1 unit of each token left, as planned", None);

        let lp = self.balances(&self.lp, &self.x, &self.y).await?;
        // The other pair still has 1,000 Y of the same user.
        let start = 2 * START_BALANCE - 1_000 * ONE;
        ensure!(lp.0 + lp.1 > start, "providing liquidity lost money");
        passed(
            &format!("the provider earned {} units", lp.0 + lp.1 - start),
            None,
        );
        Ok(())
    }

    /// What bigger actions cost.
    async fn measure(&self, pair: &ContractInfo) -> Result<()> {
        section("Gas of bigger actions");
        self.deposit(pair, "", 12).await?;
        self.deposit(pair, "", 25).await?;
        let swap = |amount: u128, tokens: &[&ContractInfo]| {
            lb_router::ExecuteMsg::SwapExactTokensForTokens {
                amount_in: amount.into(),
                amount_out_min: Uint128::zero(),
                path: path(tokens),
                to: self.trader.addr().to_string(),
                deadline: NEVER,
            }
        };
        for amount in [ONE, 1_500 * ONE, 1_000 * ONE] {
            let start = self.active_id(pair).await?;
            let msg = swap(amount, &[&self.z, &self.y]);
            let done = self
                .chain
                .execute(&self.trader, &self.router, &msg, GAS)
                .await?;
            let crossed = start - self.active_id(pair).await?;
            passed(&format!("swap across {crossed} bins"), Some(done.gas));
        }
        let msg = lb_pair::ExecuteMsg::ApproveForAll {
            spender: self.router.address.to_string(),
            approved: true,
        };
        self.chain.execute(&self.lp, pair, &msg, GAS).await?;
        self.withdraw(pair, 1, "withdraw from all bins").await?;
        ensure!(self.held(pair).await? == self.protocol_fees(pair).await?);
        Ok(())
    }

    // helpers

    async fn ok(
        &self,
        user: &User,
        contract: &ContractInfo,
        msg: &impl Serialize,
        step: &str,
    ) -> Result<Done> {
        let done = self
            .chain
            .execute(user, contract, msg, GAS)
            .await
            .wrap_err_with(|| step.to_string())?;
        passed(step, Some(done.gas));
        Ok(done)
    }

    async fn refused(
        &self,
        user: &User,
        contract: &ContractInfo,
        msg: &impl Serialize,
        reason: &str,
        step: &str,
    ) -> Result<()> {
        match self.chain.execute(user, contract, msg, GAS).await {
            Ok(_) => bail!("{step}: this must be refused"),
            Err(error) => {
                let error = error.to_string();
                ensure!(error.contains(reason), "{step}: wrong error: {error}");
                let error = error.chars().take(110).collect::<String>();
                println!("  refused {step}: {error}");
                Ok(())
            }
        }
    }

    async fn query<T: serde::de::DeserializeOwned>(
        &self,
        contract: &ContractInfo,
        msg: &(impl Serialize + std::fmt::Debug),
    ) -> Result<T> {
        self.chain
            .query(&self.stranger, contract, msg)
            .await
            .wrap_err_with(|| format!("{msg:?}"))
    }

    async fn query_refused(
        &self,
        contract: &ContractInfo,
        msg: &(impl Serialize + std::fmt::Debug),
        reason: &str,
    ) -> Result<()> {
        let answer = self.query::<serde_json::Value>(contract, msg).await;
        let Err(error) = answer else {
            bail!("{msg:?} must be refused");
        };
        let error = error.root_cause().to_string();
        ensure!(error.contains(reason), "wrong error: {error}");
        ensure!(!error.contains("panic"), "crash: {error}");
        Ok(())
    }

    /// Lets the token pass the message on to the router.
    async fn send_to_router(
        &self,
        token: &ContractInfo,
        amount: u128,
        msg: &lb_router::ExecuteMsg,
        step: &str,
    ) -> Result<lb_router::SwapResponse> {
        let [first, second] = match msg {
            lb_router::ExecuteMsg::SwapExactTokensForTokens { path, .. }
            | lb_router::ExecuteMsg::SwapTokensForExactTokens { path, .. } => {
                [&path.token_path[0], &path.token_path[1]].map(|t| t.into_contract_info().unwrap())
            }
            _ => unreachable!("only swaps can be paid like this"),
        };
        let before = self.balances(&self.trader, &first, &second).await?;
        let send = TokenMsg::Send {
            recipient: self.router.address.to_string(),
            recipient_code_hash: None,
            amount: amount.into(),
            msg: Some(to_binary(msg)?),
            memo: None,
            padding: None,
        };
        self.ok(&self.trader, token, &send, step).await?;
        // The answer belongs to the token here, so look at the money.
        let after = self.balances(&self.trader, &first, &second).await?;
        Ok(lb_router::SwapResponse {
            amount_in: (before.0 - after.0).into(),
            amount_out: (after.1 - before.1).into(),
        })
    }

    /// Withdraws one part of `parts` of everything that the provider has in the pair.
    async fn withdraw(&self, pair: &ContractInfo, parts: u32, step: &str) -> Result<()> {
        let key = lb_pair::ExecuteMsg::SetViewingKey {
            key: KEY.to_string(),
            padding: None,
        };
        self.chain.execute(&self.lp, pair, &key, GAS).await?;
        let query = lb_pair::QueryMsg::UserBalances {
            account: self.lp.addr().to_string(),
            key: KEY.to_string(),
            page: None,
            page_size: Some(100),
        };
        let owned: lb_token::UserBalancesResponse = self.query(pair, &query).await?;
        ensure!(owned.total as usize == owned.balances.len());
        let [token_x, token_y] = self.tokens_of(pair).await?;
        let msg = lb_router::ExecuteMsg::RemoveLiquidity {
            token_x: token_x.clone(),
            token_y: token_y.clone(),
            bin_step: BIN_STEP,
            amount_x_min: Uint128::one(),
            amount_y_min: Uint128::one(),
            ids: owned.balances.iter().map(|balance| balance.id).collect(),
            amounts: owned
                .balances
                .iter()
                .map(|balance| balance.balance / Uint256::from(parts))
                .collect(),
            to: self.lp.addr().to_string(),
            deadline: NEVER,
        };
        let before = self.balances(&self.lp, &token_x, &token_y).await?;
        let step = format!("{step} ({} bins)", owned.total);
        let done = self.ok(&self.lp, &self.router, &msg, &step).await?;
        let answer: lb_router::RemoveLiquidityResponse = done.json()?;
        let after = self.balances(&self.lp, &token_x, &token_y).await?;
        ensure!(after.0 - before.0 == answer.amount_x.u128());
        ensure!(after.1 - before.1 == answer.amount_y.u128());
        self.assert_solvent().await
    }

    async fn balance(&self, user: &User, token: &ContractInfo) -> Result<u128> {
        let query = secret_toolkit_snip20::QueryMsg::Balance {
            address: user.addr().to_string(),
            key: KEY.to_string(),
        };
        match self.query(token, &query).await? {
            AuthenticatedQueryResponse::Balance { amount } => Ok(amount.u128()),
            _ => bail!("the token did not answer with a balance"),
        }
    }

    async fn balances(
        &self,
        user: &User,
        one: &ContractInfo,
        two: &ContractInfo,
    ) -> Result<(u128, u128)> {
        Ok((
            self.balance(user, one).await?,
            self.balance(user, two).await?,
        ))
    }

    async fn active_id(&self, pair: &ContractInfo) -> Result<u32> {
        let answer: lb_pair::ActiveIdResponse =
            self.query(pair, &lb_pair::QueryMsg::GetActiveId {}).await?;
        Ok(answer.active_id)
    }

    async fn tokens_of(&self, pair: &ContractInfo) -> Result<[ContractInfo; 2]> {
        let x: lb_pair::TokenXResponse = self.query(pair, &lb_pair::QueryMsg::GetTokenX {}).await?;
        let y: lb_pair::TokenYResponse = self.query(pair, &lb_pair::QueryMsg::GetTokenY {}).await?;
        Ok([x.token_x, y.token_y].map(|token| token.into_contract_info().unwrap()))
    }

    async fn protocol_fees(&self, pair: &ContractInfo) -> Result<(u128, u128)> {
        let query = lb_pair::QueryMsg::GetProtocolFees {};
        let fees: lb_pair::ProtocolFeesResponse = self.query(pair, &query).await?;
        Ok((fees.protocol_fee_x.u128(), fees.protocol_fee_y.u128()))
    }

    /// What the pair thinks it has: the reserves for the providers, and the protocol fees.
    async fn held(&self, pair: &ContractInfo) -> Result<(u128, u128)> {
        let query = lb_pair::QueryMsg::GetReserves {};
        let reserves: lb_pair::ReservesResponse = self.query(pair, &query).await?;
        let fees = self.protocol_fees(pair).await?;
        Ok((
            reserves.reserve_x.u128() + fees.0,
            reserves.reserve_y.u128() + fees.1,
        ))
    }

    /// The tokens that the users do not have must be in the two pairs, because the router keeps
    /// nothing. So this compares the books of the pairs with the books of the tokens.
    async fn assert_solvent(&self) -> Result<()> {
        let mut missing = [4 * START_BALANCE; 3];
        for user in [&self.owner, &self.lp, &self.trader, &self.stranger] {
            for (left, token) in missing.iter_mut().zip([&self.x, &self.y, &self.z]) {
                *left -= self.balance(user, token).await?;
            }
        }
        let query = |token: &ContractInfo| lb_factory::QueryMsg::GetLbPairInformation {
            token_x: token.clone().into(),
            token_y: self.y.clone().into(),
            bin_step: BIN_STEP,
        };
        let mut books = [0; 3];
        for (place, token) in [(0, &self.x), (2, &self.z)] {
            let info: lb_factory::LbPairInformationResponse =
                self.query(&self.factory, &query(token)).await?;
            let held = self
                .held(&info.lb_pair_information.lb_pair.contract)
                .await?;
            books[place] += held.0;
            books[1] += held.1;
        }
        ensure!(missing == books, "tokens {missing:?}, pairs {books:?}");
        passed("the pairs have exactly the tokens that they owe", None);
        Ok(())
    }

    /// `Sweep` fails for the owner when the router has nothing.
    async fn balance_of_router(&self) -> Result<(u128, u128)> {
        let mut found = [0; 2];
        for (found, token) in found.iter_mut().zip([&self.x, &self.y]) {
            let before = self.balance(&self.owner, token).await?;
            let msg = lb_router::ExecuteMsg::Sweep {
                token: token.clone().into(),
                to: self.owner.addr().to_string(),
                amount: Uint128::MAX,
            };
            let _ = self
                .chain
                .execute(&self.owner, &self.router, &msg, GAS)
                .await;
            *found = self.balance(&self.owner, token).await? - before;
        }
        Ok(found.into())
    }

    /// Contracts must not tell the world who does what. The chain itself names the sender of the
    /// transaction, in events that do not come from contracts.
    fn nobody_is_named(&self, done: &Done) -> Result<()> {
        let users = [&self.owner, &self.lp, &self.trader, &self.stranger].map(|user| user.addr());
        let mut seen = 0;
        for (event, key, value) in &done.attributes {
            if !event.starts_with("wasm") {
                continue;
            }
            seen += 1;
            ensure!(
                !users.iter().any(|user| value.contains(user.as_str())),
                "{event} shows a user: {key} = {value}"
            );
        }
        ensure!(seen > 0, "no events");
        passed("its events do not show who swapped", None);
        Ok(())
    }

    fn permit(&self, user: &User, pair: &ContractInfo, chain_id: &str) -> lb_token::Permit {
        let params = serde_json::json!({
            "allowed_tokens": [pair.address],
            "permissions": ["balance"],
            "permit_name": "test",
        });
        // What a wallet signs: sorted keys and no spaces.
        let document = serde_json::json!({
            "account_number": "0",
            "chain_id": chain_id,
            "fee": { "amount": [{ "amount": "0", "denom": "uscrt" }], "gas": "1" },
            "memo": "",
            "msgs": [{ "type": "query_permit", "value": params }],
            "sequence": "0",
        });
        let bytes = serde_json::to_vec(&document).unwrap();
        let key = user.signing_key();
        let permit = serde_json::json!({
            "params": {
                "allowed_tokens": [pair.address],
                "permissions": ["balance"],
                "permit_name": "test",
                "chain_id": chain_id,
            },
            "signature": {
                "pub_key": {
                    "type": "tendermint/PubKeySecp256k1",
                    "value": Binary::from(key.public_key().to_bytes()),
                },
                "signature": Binary::from(key.sign(&bytes).unwrap().to_vec()),
            },
        });
        serde_json::from_value(permit).unwrap()
    }
}

fn path(tokens: &[&ContractInfo]) -> lb_router::Path {
    let swaps = tokens.len() - 1;
    lb_router::Path {
        pair_bin_steps: vec![BIN_STEP; swaps],
        versions: vec![lb_router::Version::V2_2; swaps],
        token_path: tokens.iter().map(|&token| token.clone().into()).collect(),
    }
}

fn raw(contract: &ContractInfo) -> RawContract {
    RawContract {
        address: contract.address.to_string(),
        code_hash: contract.code_hash.clone(),
    }
}

fn section(name: &str) {
    println!("\n{name}");
}

fn passed(step: &str, gas: Option<u64>) {
    match gas {
        Some(gas) => println!("  ok      {step}: {gas} gas"),
        None => println!("  ok      {step}"),
    }
}
