//! A small client: send messages, read answers and errors, and note the gas.

use crate::account::Account;
use base64::prelude::{Engine as _, BASE64_STANDARD};
use color_eyre::{
    eyre::{bail, eyre, OptionExt, WrapErr},
    Result,
};
use cosmwasm_std::{Addr, ContractInfo};
use nanorand::Rng;
use prost::Message;
use secretrs::{
    compute::{MsgExecuteContract, MsgInstantiateContract, MsgMigrateContract, MsgStoreCode},
    grpc_clients::{AuthQueryClient, ComputeQueryClient, RegistrationQueryClient, TxServiceClient},
    proto::{
        cosmos::{
            auth::v1beta1::{BaseAccount, QueryAccountRequest},
            base::abci::v1beta1::{TxMsgData, TxResponse},
            tx::v1beta1::{BroadcastTxRequest, GetTxRequest},
        },
        secret::compute::v1beta1::{
            self as proto, MsgExecuteContractResponse, MsgInstantiateContractResponse,
            MsgStoreCodeResponse, QueryByCodeIdRequest, QueryByContractAddressRequest,
            QuerySecretContractRequest,
        },
    },
    tx::{Body, Fee, Msg, SignDoc, SignerInfo},
    utils::EnigmaUtils,
    AccountId, Any, Coin,
};
use serde::{de::DeserializeOwned, Serialize};
use std::time::{Duration, Instant};
use tokio::time::sleep;
use tonic::transport::Channel;

/// Only LocalSecret has this name, and a signature is good for one chain only. So this program
/// cannot do anything on a public chain, even if somebody gives it the address of one.
const CHAIN_ID: &str = "secretdev-1";

pub struct User {
    account: Account,
    utils: EnigmaUtils,
}

impl User {
    pub fn addr(&self) -> Addr {
        self.account.addr()
    }

    pub fn signing_key(&self) -> secretrs::crypto::secp256k1::SigningKey {
        self.account.signing_key()
    }
}

/// A transaction that worked.
pub struct Done {
    pub gas: u64,
    pub data: Vec<u8>,
    /// Type, key and value of every attribute, as everybody can read them on the chain.
    pub attributes: Vec<(String, String, String)>,
}

impl Done {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.data)
            .wrap_err_with(|| format!("data: {}", String::from_utf8_lossy(&self.data)))
    }
}

pub struct Chain {
    enclave_key: [u8; 32],
    auth: AuthQueryClient<Channel>,
    compute: ComputeQueryClient<Channel>,
    tx: TxServiceClient<Channel>,
}

impl Chain {
    pub async fn connect(url: &str) -> Result<Self> {
        let channel = Channel::builder(url.parse()?)
            .timeout(Duration::from_secs(60))
            .connect()
            .await
            .wrap_err("Is the local chain running? `make start-server`")?;
        let key = RegistrationQueryClient::new(channel.clone())
            .tx_key(())
            .await?
            .into_inner()
            .key;

        Ok(Self {
            enclave_key: key[..32].try_into()?,
            auth: AuthQueryClient::new(channel.clone()),
            compute: ComputeQueryClient::new(channel.clone())
                .max_decoding_message_size(usize::MAX)
                .max_encoding_message_size(usize::MAX),
            tx: TxServiceClient::new(channel)
                .max_decoding_message_size(usize::MAX)
                .max_encoding_message_size(usize::MAX),
        })
    }

    pub fn user(&self, account: Account) -> User {
        let mut seed = [0; 32];
        nanorand::tls_rng().fill_bytes(&mut seed);
        User {
            account,
            utils: EnigmaUtils::from_io_key(Some(seed), self.enclave_key),
        }
    }

    /// Signs and sends one message, and waits until it is in a block.
    async fn send(&self, user: &User, msg: Any, gas: u64) -> Result<TxResponse> {
        let key = user.account.signing_key();
        let account = self
            .auth
            .clone()
            .account(QueryAccountRequest {
                address: user.addr().to_string(),
            })
            .await?
            .into_inner()
            .account
            .and_then(|any| any.to_msg::<BaseAccount>().ok())
            .ok_or_eyre("no such account")?;

        let body = Body::new(vec![msg], "", 0u32);
        let fee = Coin {
            amount: u128::from(gas) / 10,
            denom: "uscrt".parse()?,
        };
        let auth_info = SignerInfo::single_direct(Some(key.public_key()), account.sequence)
            .auth_info(Fee::from_amount_and_gas(fee, gas));
        let doc = SignDoc::new(
            &body,
            &auth_info,
            &CHAIN_ID.parse()?,
            account.account_number,
        )?;
        let request = BroadcastTxRequest {
            tx_bytes: doc.sign(&key)?.to_bytes()?,
            mode: 2, // wait for the first check only
        };

        let mut tx = self.tx.clone();
        let sent = tx
            .broadcast_tx(request)
            .await?
            .into_inner()
            .tx_response
            .ok_or_eyre("no answer")?;
        if sent.code != 0 {
            return Ok(sent);
        }

        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(90) {
            sleep(Duration::from_millis(200)).await;
            let request = GetTxRequest {
                hash: sent.txhash.clone(),
            };
            if let Ok(answer) = tx.get_tx(request).await {
                return answer.into_inner().tx_response.ok_or_eyre("no answer");
            }
        }
        bail!("transaction {} did not get into a block", sent.txhash)
    }

    /// The gas and the encoded answer, or the error in readable form.
    fn finish(user: &User, nonce: Option<[u8; 32]>, tx: &TxResponse) -> Result<Vec<u8>> {
        if tx.code != 0 {
            bail!("{}", readable(user, nonce, &tx.raw_log));
        }
        let answers = TxMsgData::decode(hex::decode(&tx.data)?.as_slice())?;
        Ok(answers
            .msg_responses
            .into_iter()
            .next()
            .ok_or_eyre("no answer")?
            .value)
    }

    /// Returns the code id, the code hash and the gas.
    pub async fn store(&self, user: &User, wasm_byte_code: Vec<u8>) -> Result<(u64, String, u64)> {
        let msg = MsgStoreCode {
            sender: user.account.id(),
            wasm_byte_code,
            source: None,
            builder: None,
        };
        let tx = self.send(user, msg.to_any()?, 6_000_000).await?;
        let answer = Self::finish(user, None, &tx)?;
        let code_id = MsgStoreCodeResponse::decode(answer.as_slice())?.code_id;
        let code_hash = self
            .compute
            .clone()
            .code_hash_by_code_id(QueryByCodeIdRequest { code_id })
            .await?
            .into_inner()
            .code_hash;
        Ok((code_id, code_hash, tx.gas_used as u64))
    }

    /// `migratable` lets the user replace the code later.
    pub async fn instantiate(
        &self,
        user: &User,
        (code_id, code_hash): (u64, &str),
        msg: &impl Serialize,
        migratable: bool,
    ) -> Result<(ContractInfo, u64)> {
        let secret = user.utils.encrypt(code_hash, msg)?;
        let nonce = secret.nonce();
        let msg = MsgInstantiateContract {
            sender: user.account.id(),
            admin: None,
            code_id,
            label: format!("test {}", nanorand::tls_rng().generate::<u64>()),
            init_msg: secret.into_inner(),
        };
        let mut msg = proto::MsgInstantiateContract::from(msg);
        if migratable {
            // `secretrs` ignores the admin
            msg.admin = user.addr().to_string();
        }
        let tx = self.send(user, Any::from_msg(&msg)?, 3_000_000).await?;
        let answer = Self::finish(user, Some(nonce), &tx)?;
        let contract = ContractInfo {
            address: Addr::unchecked(
                MsgInstantiateContractResponse::decode(answer.as_slice())?.address,
            ),
            code_hash: code_hash.to_string(),
        };
        Ok((contract, tx.gas_used as u64))
    }

    pub async fn execute(
        &self,
        user: &User,
        contract: &ContractInfo,
        msg: &impl Serialize,
        gas: u64,
    ) -> Result<Done> {
        let secret = user.utils.encrypt(&contract.code_hash, msg)?;
        let nonce = secret.nonce();
        let msg = MsgExecuteContract {
            sender: user.account.id(),
            contract: account_id(&contract.address)?,
            msg: secret.into_inner(),
            sent_funds: vec![],
        };
        let tx = self.send(user, msg.to_any()?, gas).await?;
        let answer = Self::finish(user, Some(nonce), &tx)?;
        let data = MsgExecuteContractResponse::decode(answer.as_slice())?.data;

        Ok(Done {
            gas: tx.gas_used as u64,
            data: match data.is_empty() {
                true => vec![],
                false => BASE64_STANDARD.decode(user.utils.decrypt(&nonce, &data)?)?,
            },
            attributes: tx
                .events
                .iter()
                .flat_map(|event| {
                    event.attributes.iter().map(|attribute| {
                        (
                            event.r#type.clone(),
                            String::from_utf8_lossy(attribute.key.as_ref()).into_owned(),
                            String::from_utf8_lossy(attribute.value.as_ref()).into_owned(),
                        )
                    })
                })
                .collect(),
        })
    }

    pub async fn migrate(
        &self,
        user: &User,
        contract: &ContractInfo,
        (code_id, code_hash): (u64, &str),
        msg: &impl Serialize,
    ) -> Result<()> {
        let secret = user.utils.encrypt(code_hash, msg)?;
        let nonce = secret.nonce();
        let msg = MsgMigrateContract {
            sender: user.account.id(),
            contract: account_id(&contract.address)?,
            code_id,
            msg: secret.into_inner(),
        };
        let tx = self.send(user, msg.to_any()?, 3_000_000).await?;
        Self::finish(user, Some(nonce), &tx).map(|_| ())
    }

    pub async fn query<T: DeserializeOwned>(
        &self,
        user: &User,
        contract: &ContractInfo,
        msg: &impl Serialize,
    ) -> Result<T> {
        let secret = user.utils.encrypt(&contract.code_hash, msg)?;
        let nonce = secret.nonce();
        let answer = self
            .compute
            .clone()
            .query_secret_contract(QuerySecretContractRequest {
                contract_address: contract.address.to_string(),
                query: secret.into_inner(),
            })
            .await
            .map_err(|status| eyre!("{}", readable(user, Some(nonce), status.message())))?
            .into_inner()
            .data;
        let json = BASE64_STANDARD.decode(user.utils.decrypt(&nonce, &answer)?)?;
        serde_json::from_slice(&json)
            .wrap_err_with(|| format!("answer: {}", String::from_utf8_lossy(&json)))
    }

    pub async fn label(&self, contract: &ContractInfo) -> Result<String> {
        Ok(self
            .compute
            .clone()
            .contract_info(QueryByContractAddressRequest {
                contract_address: contract.address.to_string(),
            })
            .await?
            .into_inner()
            .contract_info
            .ok_or_eyre("no such contract")?
            .label)
    }
}

fn account_id(address: &Addr) -> Result<AccountId> {
    address.as_str().parse().map_err(|e| eyre!("{e}"))
}

/// Contract errors are encrypted for the sender.
fn readable(user: &User, nonce: Option<[u8; 32]>, log: &str) -> String {
    let secret = nonce.and_then(|nonce| {
        let text = log.split_once("encrypted: ")?.1.split(':').next()?;
        let bytes = BASE64_STANDARD.decode(text.trim()).ok()?;
        String::from_utf8(user.utils.decrypt(&nonce, &bytes).ok()?).ok()
    });
    secret.unwrap_or_else(|| log.to_string())
}
