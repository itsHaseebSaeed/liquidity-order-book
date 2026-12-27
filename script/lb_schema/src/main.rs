//! Writes the JSON schemas of all contracts to `schema/`. Run it from the root of the repository.

use cosmwasm_schema::{export_schema, generate_api, remove_schemas, schema_for, Api};
use liquidity_book::interfaces::*;
use std::{
    env,
    fs::{create_dir_all, write},
    path::PathBuf,
};

fn main() {
    export(generate_api! {
        name: "lb_factory",
        instantiate: lb_factory::InstantiateMsg,
        execute: lb_factory::ExecuteMsg,
        query: lb_factory::QueryMsg,
    });
    export(generate_api! {
        name: "lb_hooks",
        instantiate: lb_hooks::InstantiateMsg,
        execute: lb_hooks::ExecuteMsg,
        query: lb_hooks::QueryMsg,
    });
    export(generate_api! {
        name: "lb_quoter",
        instantiate: lb_quoter::InstantiateMsg,
        query: lb_quoter::QueryMsg,
    });

    let raw_dir = export(generate_api! {
        name: "lb_pair",
        instantiate: lb_pair::InstantiateMsg,
        execute: lb_pair::ExecuteMsg,
        query: lb_pair::QueryMsg,
    });
    // the data that the execute messages return
    export_schema(&schema_for!(lb_pair::MintResponse), &raw_dir);
    export_schema(&schema_for!(lb_pair::BurnResponse), &raw_dir);
    export_schema(&schema_for!(lb_token::ExecuteAnswer), &raw_dir);

    let raw_dir = export(generate_api! {
        name: "lb_router",
        instantiate: lb_router::InstantiateMsg,
        execute: lb_router::ExecuteMsg,
        query: lb_router::QueryMsg,
    });
    export_schema(&schema_for!(lb_router::CreateLbPairResponse), &raw_dir);
    export_schema(&schema_for!(lb_router::AddLiquidityResponse), &raw_dir);
    export_schema(&schema_for!(lb_router::RemoveLiquidityResponse), &raw_dir);
    export_schema(&schema_for!(lb_router::SwapResponse), &raw_dir);
}

/// Returns the folder with one file for each message.
fn export(api: Api) -> PathBuf {
    let out_dir = env::current_dir()
        .unwrap()
        .join("schema")
        .join(&api.contract_name);
    let raw_dir = out_dir.join("raw");
    create_dir_all(&raw_dir).unwrap();
    remove_schemas(&out_dir).unwrap();
    remove_schemas(&raw_dir).unwrap();

    let path = out_dir.join(format!("{}.json", api.contract_name));
    let api = api.render();
    write(&path, api.to_string().unwrap() + "\n").unwrap();
    println!("Exported the full API as {}", path.display());

    for (filename, json) in api.to_schema_files().unwrap() {
        write(raw_dir.join(filename), json + "\n").unwrap();
    }
    raw_dir
}
