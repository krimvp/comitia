//! Loopback HTTP adapter, credential-bound remote client and MCP stdio bridge.
mod inspector;
mod listener;
mod machine;
pub use machine::Machine;
mod mcp;
mod wire;
pub use mcp::{mcp, mcp_with_sessions};

pub fn legacy_response(route: &str, input: Value) -> Result<Value, Error> {
    wire::translate(route, input, false)
}
mod server;
pub use server::serve;
pub use wire::decode as decode_request;

use comitia_service::Error;
use reqwest::{Client, Url, redirect};
use serde_json::Value;
use std::net::IpAddr;
use std::time::Duration;
use wire::{CANONICAL, WIRE};

pub async fn client(
    server_url: &str,
    token: &str,
    route: &str,
    body: Value,
) -> Result<Value, Error> {
    Remote::new(server_url, token)?.call(route, body).await
}

enum Credential<'a> {
    Bearer(&'a str),
    Machine(&'a Machine),
}

struct Remote<'a> {
    client: Client,
    url: Url,
    credential: Credential<'a>,
    sessions: Option<&'a std::path::Path>,
}

fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(70))
        .no_proxy()
        .redirect(redirect::Policy::none())
}

fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| b.is_ascii_graphic())
}

impl<'a> Remote<'a> {
    fn new(base: &str, token: &'a str) -> Result<Self, Error> {
        if !valid_token(token) {
            return Err(Error::Unauthenticated);
        }
        let url = Url::parse(base).map_err(|_| Error::Invalid)?;
        let host = url.host_str().ok_or(Error::Invalid)?;
        let local = host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
        if (url.scheme() != "https" && !(url.scheme() == "http" && local))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || base.chars().any(char::is_whitespace)
        {
            return Err(Error::Invalid);
        }
        let client = client_builder().build().map_err(|_| Error::Internal)?;
        Ok(Self {
            client,
            url,
            credential: Credential::Bearer(token),
            sessions: None,
        })
    }

    async fn call(&self, name: &str, body: Value) -> Result<Value, Error> {
        let route = wire::route(name).ok_or(Error::NotFound)?;
        let mut url = self.url.clone();
        url.set_path(&format!("/v1/{route}"));
        let token = match self.credential {
            Credential::Bearer(token) => std::borrow::Cow::Borrowed(token),
            Credential::Machine(machine) => std::borrow::Cow::Owned(machine.bearer().await?),
        };
        let mut response = self
            .client
            .post(url)
            .bearer_auth(token.as_ref())
            .header(WIRE, CANONICAL)
            .json(&body)
            .send()
            .await
            .map_err(|_| Error::Internal)?;
        let status = response.status();
        if status == 401
            && let Credential::Machine(machine) = self.credential
        {
            machine.invalidate(&token).await;
        }
        let canonical = response.headers().get(WIRE).is_some_and(|h| h == CANONICAL);
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Internal)? {
            if bytes.len() + chunk.len() > (16 << 20) {
                return Err(Error::Internal);
            }
            bytes.extend_from_slice(&chunk);
        }
        let out = wire::decode(&bytes).map_err(|_| Error::Internal)?;
        if status != 200 {
            return Err(match status.as_u16() {
                400 => Error::Invalid,
                401 => Error::Unauthenticated,
                403 => Error::Forbidden,
                404 => Error::NotFound,
                409 if out["code"] == "stale_claim" => Error::StaleClaim,
                409 => Error::Conflict,
                _ => Error::Internal,
            });
        }
        if !out.is_object() {
            return Err(Error::Internal);
        }
        if canonical {
            Ok(out)
        } else {
            wire::translate(route, out, true)
        }
    }
}

#[cfg(test)]
mod tests;
