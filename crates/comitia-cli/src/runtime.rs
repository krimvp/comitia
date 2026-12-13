use crate::{
    Cli, Command,
    client::{Client, Request},
};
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
        return read_secret(path);
    }
    std::env::var("COMITIA_CREDENTIAL").map_err(|_| Error::Unauthenticated.into())
}

pub fn read_secret(path: &std::path::Path) -> Result<String, Failure> {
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
    Ok(s.trim_end().to_owned())
}

async fn service(config: &Config, policy: Option<&std::path::Path>) -> Result<Service, Failure> {
    let verifier = policy.map(comitia_identity::Verifier::load).transpose()?;
    let store = Store::open(config, false).await?;
    if config.production
        && let Store::Remote(pool) = &store
    {
        let mut connection = pool
            .acquire()
            .await
            .map_err(|_| "cannot check runtime role")?;
        comitia_postgres::check_runtime(&mut connection).await?;
    }
    let service = Service::new(store);
    Ok(match verifier {
        Some(v) => service.with_identity(v),
        None => service,
    })
}

pub enum Endpoint<'a> {
    Local(Service, &'a str),
    Remote(&'a str, &'a str),
    Machine(&'a comitia_http::Machine),
}

impl Endpoint<'_> {
    pub async fn call(&self, route: &str, body: Value) -> Result<Value, Error> {
        match self {
            Self::Local(service, secret) => service.call(secret, route, body).await,
            Self::Machine(machine) => machine.call(route, body).await,
            Self::Remote(url, secret) => comitia_http::client(url, secret, route, body).await,
        }
    }
}

fn input() -> Result<Value, Error> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(2_097_153)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Invalid)?;
    if bytes.len() > 2_097_152 {
        return Err(Error::Invalid);
    }
    comitia_http::decode_request(&bytes)
}

pub async fn execute(cli: Cli, name: &str) -> Result<Option<Value>, Failure> {
    if let Command::Version = cli.command {
        let mut version = json!({"name":name,"version":env!("CARGO_PKG_VERSION")});
        if name == "comitia" {
            version["revision"] = json!(option_env!("COMITIA_BUILD_REVISION").unwrap_or("unknown"));
            version["dirty"] = json!(option_env!("COMITIA_BUILD_DIRTY").unwrap_or("unknown"));
        }
        return Ok(Some(version));
    }
    let from_env = std::env::var("COMITIA_SERVER_URL")
        .ok()
        .filter(|v| !v.is_empty());
    let url = cli.server_url.clone().or_else(|| from_env.clone());
    if cli.agent_file.is_some()
        && (url.is_some()
            || std::env::var_os("COMITIA_CREDENTIAL").is_some()
            || !matches!(
                cli.command,
                Command::Call { .. } | Command::Client(_) | Command::Mcp { sessions_dir: None }
            ))
    {
        return Err("agent file requires a client command without other credentials, sessions directory or server override".into());
    }
    if matches!(
        cli.command,
        Command::Mcp { .. }
            | Command::Call { .. }
            | Command::Client(_)
            | Command::CredentialCheck { .. }
    ) {
        // A wrapper-provided credential must stay pinned to its selected server,
        // even when a global flag follows the subcommand.
        if from_env.is_some() && url != from_env && cli.credential_file.is_none() {
            return Err("server override conflicts with credential endpoint".into());
        }
        let machine;
        let secret;
        let endpoint = if let Some(path) = &cli.agent_file {
            machine = comitia_http::Machine::connect(&read_secret(path)?).await?;
            if matches!(cli.command, Command::Mcp { .. }) {
                machine.mcp().await?;
                return Ok(None);
            }
            Endpoint::Machine(&machine)
        } else {
            secret = credential(&cli)?;
            if let Command::Mcp { sessions_dir } = cli.command {
                let sessions_dir = sessions_dir.or_else(|| {
                    std::env::var_os("COMITIA_SESSIONS_DIR")
                        .filter(|value| !value.is_empty())
                        .map(std::path::PathBuf::from)
                });
                comitia_http::mcp_with_sessions(
                    url.as_deref().ok_or("mcp requires --server-url")?,
                    &secret,
                    sessions_dir.as_deref(),
                )
                .await?;
                return Ok(None);
            }
            match &url {
                Some(url) => Endpoint::Remote(url, &secret),
                None => {
                    let config = Config::load(cli.config.as_deref(), cli.overrides)?;
                    Endpoint::Local(
                        service(&config, cli.identity_policy.as_deref()).await?,
                        &secret,
                    )
                }
            }
        };
        let v1 = name == "comitia";
        let result = match cli.command {
            Command::Call { route } => endpoint.call(&route, input()?).await?,
            Command::CredentialCheck {
                context_id,
                permissions,
            } => {
                let Endpoint::Local(s, raw) = endpoint else {
                    return Err("credential-check requires local configuration".into());
                };
                s.check_permissions(raw, &context_id, permissions).await?;
                json!({"ok":true})
            }
            Command::Client(command) => {
                if let Client::Watch(watch) = *command {
                    watch.run(&endpoint, v1).await?;
                    return Ok(None);
                }
                let Request(route, body, field) = command.request()?;
                let mut response = endpoint.call(route, body).await?;
                if v1 {
                    response = comitia_http::legacy_response(route, response)?;
                }
                match field {
                    "" => response,
                    "cursor" => json!({"sequence":response["cursor"]}),
                    "ok" => json!({"ok":true}),
                    "archived" => json!({"archived":true}),
                    _ => response.get_mut(field).ok_or(Error::Internal)?.take(),
                }
            }
            _ => unreachable!(),
        };
        return Ok(Some(result));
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
                let recovered = service.recover_admin(&principal_id).await?;
                Ok(Some(if name == "comitia" {
                    comitia_http::legacy_response("recover-admin", recovered)?
                } else {
                    recovered
                }))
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

pub fn finish(result: Result<Option<Value>, Failure>, v1: bool) -> ExitCode {
    match result {
        Ok(value) => {
            if let Some(value) = value {
                println!("{value}");
            }
            ExitCode::SUCCESS
        }
        Err(Failure(code, message)) => {
            if v1 {
                eprintln!("{}", json!({"error":message}));
            } else {
                eprintln!("{message}");
            }
            ExitCode::from(code)
        }
    }
}
