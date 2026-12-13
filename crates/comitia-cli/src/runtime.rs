use crate::{Cli, Command};
use comitia_config::Config;
use comitia_service::{Error, Service, Store};
use serde_json::{Value, json};
use std::{io::Read, process::ExitCode};

pub struct Failure(pub u8, pub &'static str);
impl From<&'static str> for Failure {
    fn from(s: &'static str) -> Self {
        Self(1, s)
    }
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid => Self(2, "invalid request"),
            Error::Unauthenticated => Self(3, "unauthenticated"),
            Error::Forbidden => Self(4, "forbidden"),
            Error::NotFound => Self(5, "not found"),
            Error::Conflict => Self(6, "conflict"),
            Error::StaleClaim => Self(6, "stale task claim"),
            Error::Internal => Self(1, "service unavailable"),
        }
    }
}

fn credential(cli: &Cli) -> Result<String, Failure> {
    if let Some(path) = &cli.credential_file {
        let error = "credential must be in a private regular file";
        if path.is_symlink() || !path.is_file() {
            return Err(error.into());
        }
        let f = std::fs::File::open(path).map_err(|_| error)?;
        let meta = f.metadata().map_err(|_| error)?;
        if !meta.is_file() {
            return Err(error.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(error.into());
            }
        }
        let mut s = String::new();
        f.take(4097).read_to_string(&mut s).map_err(|_| error)?;
        if s.len() > 4096 {
            return Err(error.into());
        }
        return Ok(s.trim_end().to_owned());
    }
    std::env::var("COMITIA_CREDENTIAL").map_err(|_| Error::Unauthenticated.into())
}

async fn service(config: &Config, policy: Option<&std::path::Path>) -> Result<Service, Failure> {
    let verifier = policy.map(comitia_identity::Verifier::load).transpose()?;
    let service = Service::new(Store::open(config, false).await?);
    Ok(match verifier {
        Some(v) => service.with_identity(v),
        None => service,
    })
}

pub async fn execute(cli: Cli) -> Result<Option<Value>, Failure> {
    let url = cli
        .server_url
        .clone()
        .or_else(|| std::env::var("COMITIA_SERVER_URL").ok());
    if let Command::Version = cli.command {
        return Ok(Some(
            json!({"name":"comitia-rs","version":env!("CARGO_PKG_VERSION")}),
        ));
    }
    if matches!(
        cli.command,
        Command::Mcp
            | Command::Call { .. }
            | Command::Replay { .. }
            | Command::Cursor { .. }
            | Command::ServerInfo
    ) {
        let secret = credential(&cli)?;
        if let Command::Mcp = cli.command {
            comitia_http::mcp(url.as_deref().ok_or("mcp requires --server-url")?, &secret).await?;
            return Ok(None);
        }
        let (route, body) = match &cli.command {
            Command::ServerInfo => ("server_info".to_owned(), json!({})),
            Command::Cursor { context_id } => (
                "messages/cursor".to_owned(),
                json!({"context_id":context_id}),
            ),
            Command::Replay {
                context_id,
                after,
                limit,
            } => (
                "messages/replay".to_owned(),
                json!({"context_id":context_id,"after":after,"limit":limit}),
            ),
            Command::Call { route } => {
                let mut bytes = Vec::new();
                std::io::stdin()
                    .take(2_097_153)
                    .read_to_end(&mut bytes)
                    .map_err(|_| Error::Invalid)?;
                if bytes.len() > 2_097_152 {
                    return Err(Error::Invalid.into());
                }
                let body = comitia_http::decode_request(&bytes)?;
                (route.clone(), body)
            }
            _ => unreachable!(),
        };
        let response = if let Some(url) = url {
            comitia_http::client(&url, &secret, &route, body).await?
        } else {
            let config = Config::load(cli.config.as_deref(), cli.overrides)?;
            service(&config, cli.identity_policy.as_deref())
                .await?
                .call(&secret, &route, body)
                .await?
        };
        let output = match cli.command {
            Command::Cursor { .. } => json!({"sequence":response["cursor"]}),
            Command::Replay { .. } => response["messages"].clone(),
            Command::ServerInfo => response["server_info"].clone(),
            _ => response,
        };
        return Ok(Some(output));
    }
    if matches!(
        cli.command,
        Command::Bootstrap { .. } | Command::Serve { .. } | Command::RecoverAdmin { .. }
    ) {
        if url.is_some() {
            return Err("this command requires local configuration".into());
        }
        let config = Config::load(cli.config.as_deref(), cli.overrides)?;
        return match cli.command {
            Command::Bootstrap { name, ttl_seconds } => {
                if std::env::var("COMITIA_BOOTSTRAP_CREDENTIAL")
                    .unwrap_or_default()
                    .is_empty()
                {
                    return Err("set COMITIA_BOOTSTRAP_CREDENTIAL for one-time bootstrap".into());
                }
                if name.trim().is_empty()
                    || name.len() > 128
                    || name.chars().any(char::is_control)
                    || !(1..=31_536_000).contains(&ttl_seconds)
                {
                    return Err(Error::Invalid.into());
                }
                let service = Service::new(Store::open(&config, true).await?);
                Ok(Some(service.bootstrap(&name, ttl_seconds).await?))
            }
            Command::RecoverAdmin { principal_id } => {
                let service = Service::new(Store::open(&config, false).await?);
                Ok(Some(service.recover_admin(&principal_id).await?))
            }
            Command::Serve { listen } => {
                let service = service(&config, cli.identity_policy.as_deref()).await?;
                comitia_http::serve(service, listen).await?;
                Ok(None)
            }
            _ => unreachable!(),
        };
    }
    Ok(Some(crate::operator(cli).await?))
}

pub fn finish(result: Result<Option<Value>, Failure>) -> ExitCode {
    match result {
        Ok(value) => {
            if let Some(value) = value {
                println!("{value}");
            }
            ExitCode::SUCCESS
        }
        Err(Failure(code, message)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}
