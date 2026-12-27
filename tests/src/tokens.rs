//! SNIP-20 tokens for the simulated chain.

use crate::harness::BoxedContract;
use anyhow::Result as AnyResult;
use cosmwasm_std::{Binary, Deps, DepsMut, Empty, Env, MessageInfo, Reply, Response};
use shade_multi_test::multi::snip20::Snip20;
use shade_protocol::{multi_test::Contract, utils::MultiTestable};

/// The usual token.
pub fn plain() -> BoxedContract {
    Snip20::default().contract()
}

/// A token that tells registered contracts about every payment. The usual one does that for `Send`,
/// but not for `Transfer`.
pub fn talkative() -> BoxedContract {
    Box::new(Talkative(plain()))
}

struct Talkative(BoxedContract);

impl Contract<Empty> for Talkative {
    fn execute(
        &self,
        deps: DepsMut,
        env: Env,
        info: MessageInfo,
        msg: Vec<u8>,
    ) -> AnyResult<Response> {
        // both messages have the same fields, except for a few optional ones
        let msg = String::from_utf8(msg)?.replacen(r#"{"transfer":"#, r#"{"send":"#, 1);
        self.0.execute(deps, env, info, msg.into_bytes())
    }

    fn instantiate(
        &self,
        deps: DepsMut,
        env: Env,
        info: MessageInfo,
        msg: Vec<u8>,
    ) -> AnyResult<Response> {
        self.0.instantiate(deps, env, info, msg)
    }

    fn query(&self, deps: Deps, env: Env, msg: Vec<u8>) -> AnyResult<Binary> {
        self.0.query(deps, env, msg)
    }

    fn sudo(&self, deps: DepsMut, env: Env, msg: Vec<u8>) -> AnyResult<Response> {
        self.0.sudo(deps, env, msg)
    }

    fn reply(&self, deps: DepsMut, env: Env, msg: Reply) -> AnyResult<Response> {
        self.0.reply(deps, env, msg)
    }

    fn migrate(&self, deps: DepsMut, env: Env, msg: Vec<u8>) -> AnyResult<Response> {
        self.0.migrate(deps, env, msg)
    }
}
