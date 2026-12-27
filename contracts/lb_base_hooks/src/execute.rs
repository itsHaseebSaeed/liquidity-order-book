//! What the hooks do. Fill in the ones that you need.

use crate::Result;
use cosmwasm_std::{Binary, DepsMut, Env, Response, Uint256};
use liquidity_book::libraries::{hooks::HooksParameters, Bytes32};

pub fn on_hooks_set(
    _deps: DepsMut,
    _env: Env,
    _hooks_parameters: HooksParameters,
    _on_hooks_set_data: Option<Binary>,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn before_swap(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _to: String,
    _swap_for_y: bool,
    _amounts_in: Bytes32,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn after_swap(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _to: String,
    _swap_for_y: bool,
    _amounts_out: Bytes32,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn before_mint(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _to: String,
    _liquidity_configs: Vec<Bytes32>,
    _amounts_received: Bytes32,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn after_mint(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _to: String,
    _liquidity_configs: Vec<Bytes32>,
    _amounts_in: Bytes32,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn before_burn(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _from: String,
    _to: String,
    _ids: Vec<u32>,
    _amounts_to_burn: Vec<Uint256>,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn after_burn(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _from: String,
    _to: String,
    _ids: Vec<u32>,
    _amounts_to_burn: Vec<Uint256>,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn before_batch_transfer_from(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _from: String,
    _to: String,
    _ids: Vec<u32>,
    _amounts: Vec<Uint256>,
) -> Result<Response> {
    Ok(Response::default())
}

pub fn after_batch_transfer_from(
    _deps: DepsMut,
    _env: Env,
    _sender: String,
    _from: String,
    _to: String,
    _ids: Vec<u32>,
    _amounts: Vec<Uint256>,
) -> Result<Response> {
    Ok(Response::default())
}
