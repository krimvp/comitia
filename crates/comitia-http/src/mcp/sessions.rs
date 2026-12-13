use super::*;
use serde::Deserialize;

const PERMISSIONS: [(&str, i64); 5] = [
    ("read", 1),
    ("write", 2),
    ("claim", 4),
    ("grant", 8),
    ("create", 32),
];

pub(super) fn permission_schema() -> Value {
    json!({"type":"array","minItems":1,"uniqueItems":true,
       "items":{"type":"string","enum":PERMISSIONS.map(|p|p.0)}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    context_id: String,
    permissions: Vec<String>,
    ttl_seconds: i64,
}

impl Grant {
    fn request(self, max: i64) -> Result<Value, Error> {
        if self.permissions.is_empty()
            || !(1..=max).contains(&self.ttl_seconds)
            || self.context_id.is_empty()
        {
            return Err(Error::Invalid);
        }
        let mut bits = 0;
        for name in self.permissions {
            let (_, bit) = PERMISSIONS
                .iter()
                .find(|p| p.0 == name)
                .ok_or(Error::Invalid)?;
            if bits & bit != 0 {
                return Err(Error::Invalid);
            }
            bits |= bit;
        }
        let expiry = comitia_service::now() + chrono::Duration::seconds(self.ttl_seconds);
        Ok(
            json!({"context_id":self.context_id,"permissions":bits,"expires_at":comitia_service::timestamp(expiry)}),
        )
    }
}

pub(super) fn grant(mut args: Value) -> Result<Value, Error> {
    let session = args
        .as_object_mut()
        .and_then(|o| o.remove("session_id"))
        .ok_or(Error::Invalid)?;
    let mut grant = serde_json::from_value::<Grant>(args)
        .map_err(|_| Error::Invalid)?
        .request(31_536_000)?;
    grant["session_id"] = session;
    Ok(json!({"grant":grant}))
}

#[cfg(unix)]
mod private {
    use super::*;
    use rustix::fs::{self, Mode, OFlags};
    use std::{
        fs::{DirBuilder, File},
        io::Write,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        path::{Path, PathBuf},
    };

    pub struct Directory(File, PathBuf);

    impl Directory {
        pub fn open(path: Option<&Path>) -> Result<Self, Error> {
            let path = path
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|p| p.join(".local/share/comitia/sessions")))
                .ok_or(Error::Invalid)?;
            let path = std::path::absolute(path).map_err(|_| Error::Invalid)?;
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)
                .map_err(|_| Error::Invalid)?;
            let dir = File::from(
                fs::open(
                    &path,
                    OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                    Mode::empty(),
                )
                .map_err(|_| Error::Invalid)?,
            );
            let meta = dir.metadata().map_err(|_| Error::Invalid)?;
            if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o777 != 0o700 {
                return Err(Error::Forbidden);
            }
            Ok(Self(dir, path))
        }

        pub fn publish(&self, sid: &str, document: Value) -> Result<PathBuf, Error> {
            let name = format!("{sid}.json");
            let mut out = File::from(
                fs::openat(
                    &self.0,
                    &name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::from_raw_mode(0o600),
                )
                .map_err(|_| Error::Internal)?,
            );
            let written = (|| -> io::Result<()> {
                fs::fchmod(&out, Mode::from_raw_mode(0o600))?;
                writeln!(out, "{document}")?;
                out.sync_all()?;
                self.0.sync_all()?;
                let link = self.1.symlink_metadata()?;
                let dir = self.0.metadata()?;
                if !link.is_dir() || link.dev() != dir.dev() || link.ino() != dir.ino() {
                    return Err(io::Error::other("session directory changed"));
                }
                Ok(())
            })();
            if written.is_err() {
                let _ = fs::unlinkat(&self.0, &name, fs::AtFlags::empty());
                return Err(Error::Internal);
            }
            Ok(self.1.join(name))
        }
    }
}

#[cfg(unix)]
pub(super) async fn delegate(remote: &Remote<'_>, args: Value) -> Result<Value, Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        name: String,
        ttl_seconds: i64,
        grants: Vec<Grant>,
    }
    let Request {
        name,
        ttl_seconds,
        grants,
    } = serde_json::from_value(args).map_err(|_| Error::Invalid)?;
    if !(1..=31_536_000).contains(&ttl_seconds) || grants.is_empty() || grants.len() > 1000 {
        return Err(Error::Invalid);
    }
    let grants = grants
        .into_iter()
        .map(|g| g.request(ttl_seconds))
        .collect::<Result<Vec<_>, _>>()?;
    let dir = private::Directory::open(remote.sessions)?;
    let data = remote
        .call(
            "sessions/delegate",
            json!({"delegate":{
                "principal_name":name,"ttl_seconds":ttl_seconds,"grants":grants
            }}),
        )
        .await?;
    let session = &data["credential"]["session"];
    let sid = session["id"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Error::Internal)?;
    let publish = || {
        let ids = data["grants"]
            .as_array()
            .ok_or(Error::Internal)?
            .iter()
            .map(|g| g["id"].as_str().ok_or(Error::Internal))
            .collect::<Result<Vec<_>, _>>()?;
        let mut document = wire::translate("sessions/delegate", data.clone(), false)?;
        document["server_url"] = json!(remote.url.as_str().trim_end_matches('/'));
        let path = dir.publish(sid, document)?;
        Ok(
            json!({"session_id":sid,"principal_id":session["principal_id"],"expires_at":session["expires_at"],"grant_ids":ids,"credential_file":path}),
        )
    };
    let result = publish();
    if result.is_err()
        && remote
            .call("sessions/revoke", json!({"session_id":sid}))
            .await
            .is_err()
    {
        eprintln!("delegated credential handoff failed, revoke session {sid}");
    }
    result
}

#[cfg(not(unix))]
pub(super) async fn delegate(_: &Remote<'_>, _: Value) -> Result<Value, Error> {
    Err(Error::Forbidden)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    #[test]
    fn handoff_requires_private_directory_and_never_replaces_files() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("sessions");
        let dir = private::Directory::open(Some(&path)).unwrap();
        let file = dir.publish("fresh", json!({"test":true})).unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(dir.publish("fresh", json!({})).is_err());
        symlink(&file, path.join("link.json")).unwrap();
        assert!(dir.publish("link", json!({})).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "{\"test\":true}\n");
        let alias = home.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert!(private::Directory::open(Some(&alias)).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(private::Directory::open(Some(&path)).is_err());
    }
}
