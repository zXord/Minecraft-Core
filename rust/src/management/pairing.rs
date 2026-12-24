//! A client has a folder configuration and an independent sidebar record.
//! A missing field can be recovered from the same client's last confirmed
//! invite. Never learn a replacement pin from an unverified connection.
use super::*;
use crate::profile::Instance;

const BACKUP: &str = "protectedInviteSecret";

#[derive(Clone)]
pub(super) struct SavedInvite {
    id: String,
    sealed: String,
}

impl SavedInvite {
    fn read(item: &Instance) -> Option<Self> {
        Some(Self {
            id: item.id.clone(),
            sealed: item.extra.get(BACKUP)?.as_str()?.into(),
        })
    }

    fn recover(&self, id: &str, host: &str, port: u16) -> Result<Invite> {
        let (owner, link): (String, String) = serde_json::from_str(&unprotect(&self.sealed)?)?;
        let invite = Invite::parse(&link)?;
        ensure!(
            self.id == id && owner == id && invite.host == host && invite.port == port,
            "The connection settings changed. Enter the host's invite again."
        );
        Ok(invite)
    }
}

fn field<'a>(data: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match &data[key] {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => bail!("Invalid connection settings. Enter the host's invite again."),
    }
}

impl Session {
    pub(crate) fn has_pairing(item: &Instance) -> bool {
        item.extra
            .get(BACKUP)
            .and_then(Value::as_str)
            .is_some_and(|s| s.starts_with("dpapi:1:"))
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn remember_pairing(&mut self, root: &Root, item: &mut Instance) -> Result<()> {
        ensure!(
            item.kind == crate::profile::Kind::Client
                && item.id == self.client_id
                && item.root()? == *root,
            "Select the client being paired."
        );
        let sealed = protect(&serde_json::to_string(&(
            &self.client_id,
            self.invite.link(),
        ))?)?;
        item.extra.insert(BACKUP.into(), sealed.into());
        self.backup = SavedInvite::read(item);
        self.saved = Some(root.clone());
        Ok(())
    }

    pub(super) fn stored_invite(
        root: &Root,
        backup: Option<&SavedInvite>,
    ) -> Result<(Invite, String, String)> {
        let cfg: Value = crate::storage::read_json(&root.child(CLIENT_CONFIG)?)?;
        ensure!(
            cfg["serverProtocol"] == "https",
            "Pair this folder with an HTTPS invite"
        );
        let id = text(&cfg, "clientId")?;
        let host = text(&cfg, "serverIp")?;
        let port = port(&cfg["serverPort"])?;
        let pin = field(&cfg, "managementCertFingerprint")?
            .map(pin_sha)
            .transpose()?;
        let secret = field(&cfg, "inviteSecret")?.map(unprotect).transpose()?;
        let invite = if let Some(backup) = backup {
            let saved = backup.recover(id, host, port)?;
            ensure!(
                pin.is_none_or(|p| p == saved.pin) && secret.is_none_or(|s| s == saved.secret),
                "The host invite changed. Enter a new invite to continue."
            );
            saved
        } else {
            Invite {
                host: host.into(),
                port,
                pin: pin.context("Enter the host's invite to pair this client")?,
                secret: secret.context("Enter the host's invite to pair this client")?,
            }
        };
        Ok((invite, id.into(), text(&cfg, "clientName")?.into()))
    }

    pub(crate) fn reconnect_from(root: &Root, item: Option<&Instance>, job: &Job) -> Result<Self> {
        let backup = item.and_then(SavedInvite::read);
        if backup.is_some()
            && let Some(item) = item
        {
            ensure!(
                item.kind == crate::profile::Kind::Client && item.root()? == *root,
                "Select the paired client folder"
            );
        }
        let (invite, id, name) = Self::stored_invite(root, backup.as_ref())?;
        let mut session = Self::register_with(&invite, &id, &name, job)?.saved_at(root);
        session.backup = backup;
        Ok(session)
    }
}

#[cfg(all(test, windows, feature = "desktop"))]
#[test]
fn recovered_invites_are_limited_to_the_original_client_and_endpoint() -> Result<()> {
    use crate::profile::{Kind, Server};
    let tmp = tempfile::tempdir()?;
    let base = Root::open(tmp.path())?;
    let client = base.dir("client")?;
    let server = base.dir("server")?;
    Server {
        version: Some("1.21.1".into()),
        ..Default::default()
    }
    .save(&server)?;
    let host = Management::start(&base.dir("host")?, &server, "qa", "127.0.0.1:0".parse()?)?;
    let invite = host.invite("127.0.0.1")?;
    let mut item = Instance::new(Kind::Client, "Guest", client.path())?;
    let mut live = Session::register(&invite, &item.id, &item.name)?;
    live.remember_pairing(&client, &mut item)?;
    live.save(&client)?;
    let record = client.child(CLIENT_CONFIG)?;
    let config: Value = crate::storage::read_json(&record)?;
    for (key, value) in [
        ("serverIp", json!("localhost")),
        ("serverPort", json!(u32::from(invite.port) + 1)),
        ("serverProtocol", json!("http")),
        ("clientId", json!("other-client")),
        ("managementCertFingerprint", json!("00".repeat(32))),
        ("inviteSecret", json!(protect("another invite")?)),
        ("inviteSecret", json!(false)),
    ] {
        for missing in [
            None,
            Some(if key == "inviteSecret" {
                "managementCertFingerprint"
            } else {
                "inviteSecret"
            }),
        ] {
            let mut updated = config.clone();
            if let Some(field) = missing {
                updated.as_object_mut().unwrap().remove(field);
            }
            updated[key] = value.clone();
            write_json(&record, &updated)?;
            assert!(
                Session::stored_invite(&client, live.backup.as_ref()).is_err(),
                "accepted conflicting {key} with {missing:?} missing"
            );
        }
    }
    let mut updated = config;
    updated.as_object_mut().unwrap().remove("inviteSecret");
    updated
        .as_object_mut()
        .unwrap()
        .remove("managementCertFingerprint");
    updated["clientName"] = json!("Renamed");
    write_json(&record, &updated)?;
    assert!(Session::stored_invite(&client, None).is_err());
    let mut wrong_client = item.clone();
    wrong_client.id = "different".into();
    assert!(Session::stored_invite(&client, SavedInvite::read(&wrong_client).as_ref()).is_err());
    let restored = Session::reconnect_from(&client, Some(&item), &Job::default())?;
    assert_eq!(restored.name, "Renamed");
    assert_eq!(restored.info()?["instanceId"], "qa");
    Ok(())
}
