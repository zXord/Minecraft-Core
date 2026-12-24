use super::*;
use crate::storage::write_json;
use serde_json::json;

#[test]
fn previous_profile_list_is_read_only_and_never_imports_login_data_or_delete_rights() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let base = Root::open(temp.path())?;
    let old = base.dir("original")?;
    let home = base.dir("current")?;
    let saved = base.dir("games/old")?;
    let client = base.dir("games/client")?;
    let server = base.dir("games/host")?;
    let empty = base.dir("games/setup")?;
    let duplicate = base.dir("games/already")?;
    let mut profile = Profile::open(home.path())?;
    let new = Instance::new(Kind::Server, "Other", duplicate.path())?;
    profile.edit(|d| d.register(new.clone()))?;
    let host = Server {
        version: Some("1.21.1".into()),
        loader: Some("vanilla".into()),
        auto_start_management: true,
        ..Default::default()
    };
    host.clone().save(&server)?;
    Server::default().save(&empty)?;
    fs::write(server.child("server.jar")?, b"server")?;
    let guest = client.child(CLIENT_CONFIG)?;
    write_json(
        &guest,
        &json!({"clientId":"previous", "sessionToken":"private", "serverIp":"localhost"}),
    )?;
    old.dir("config")?;
    let source = old.child(FILE)?;
    write_json(
        &source,
        &json!({
        "appSettings":{"minimizeToTray":true, "privateOption":"never copy"},
        "instances":[
            null,
            {"id":5,"name":"obsolete"},
            {"id":"old", "type":"server","name":"Home","path":server.path(),"managementInviteSecret":"secret","createdFolder":{"anything":true}},
            {"id":"previous","type":"client","name":"Guest","path":client.path(),"inviteSecret":"secret"},
            {"id":"unfinished","type":"server","name":"Unfinished","path":empty.path()},
            {"id":"away","type":"client","name":"Away","path":saved.child("missing")?},
            {"id":"dup","type":"server","name":"Other","path":duplicate.path()},
            {"id":"unsafe","type":"server","name":"Unknown","path":saved.path()},
        ]}),
    )?;
    let raw = fs::read(&source)?;
    let before = fs::read(&guest)?;
    let rows = scan(&old, &home, &profile.data.instances, &Job::default())?;
    assert_eq!(rows.len(), 6);
    assert!(rows[0].status == Status::Ready && rows[0].note().contains("sharing"));
    assert!(rows[1].status == Status::Ready && rows[1].note().contains("fresh invite"));
    assert!(rows[2].status == Status::Setup && rows[3].status == Status::Missing);
    assert!(rows[4].status == Status::Added && rows[5].status == Status::Unavailable);
    for entry in &rows[3..] {
        assert!(entry.verify(&profile).is_err());
    }
    for entry in &rows[0..2] {
        let item = entry.verify(&profile)?;
        assert!(item.extra.is_empty());
        assert!(!item.has_receipt());
        profile.edit(|data| {
            data.instances.push(item);
            Ok(())
        })?;
        assert!(entry.verify(&profile).is_err());
    }
    assert_eq!(profile.data.selected().unwrap().id, new.id);
    let stored = fs::read_to_string(home.child(FILE)?)?;
    for secret in [
        "secret",
        "private",
        "sessionToken",
        "createdFolder",
        "managementInviteSecret",
    ] {
        assert!(!stored.contains(secret));
    }
    assert_eq!(fs::read(&source)?, raw);
    assert_eq!(fs::read(&guest)?, before);
    fs::write(empty.child(SERVER_CONFIG)?, b"{}")?;
    assert!(rows[2].verify(&profile).is_err());
    Ok(())
}

#[test]
#[ignore = "Read-only counts from explicitly supplied previous and current QA folders"]
fn previous_installation_inventory() -> Result<()> {
    let old = Root::open(Path::new(
        &std::env::var_os("MC_QA_LEGACY").context("Set MC_QA_LEGACY")?,
    ))?;
    let current = Root::open(Path::new(
        &std::env::var_os("MC_QA_CURRENT").context("Set MC_QA_CURRENT")?,
    ))?;
    let data: Data = SettingsFile::open(&current.child(FILE)?)?.read()?;
    let before = [old.child(FILE)?, current.child(FILE)?].map(|p| fingerprint(&p).unwrap());
    let rows = scan(&old, &current, &data.instances, &Job::default())?;
    let totals = [
        Status::Ready,
        Status::Setup,
        Status::Missing,
        Status::Added,
        Status::Unavailable,
    ]
    .map(|status| rows.iter().filter(|r| r.status == status).count());
    println!("Original entries (ready, unfinished, missing, listed, unavailable): {totals:?}");
    assert_eq!(
        before,
        [old.child(FILE)?, current.child(FILE)?].map(|p| fingerprint(&p).unwrap())
    );
    Ok(())
}
