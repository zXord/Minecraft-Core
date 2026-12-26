use anyhow::Result;
use minecraft_core::{
    auth::{Account, CLIENT_ID, Login},
    storage::Root,
};
use tempfile::tempdir;

#[cfg(windows)]
#[test]
fn account_store_is_user_protected_and_per_instance_offline_choices_are_never_saved() -> Result<()>
{
    let temp = tempdir()?;
    let root = Root::open(temp.path())?;
    let mut account = Account {
        skin: None,
        login: Login {
            name: "Example".into(),
            uuid: uuid::Uuid::new_v4(),
            access_token: "0".into(),
            xuid: String::new(),
        },
        refresh_token: "synthetic".into(),
        expires_at: 1000,
        client_id: CLIENT_ID.into(),
    };
    assert!(account.save(&root, "client1").is_err());
    account.login.access_token = "synthetic-session".into();
    account.client_id = uuid::Uuid::new_v4().to_string();
    assert!(account.save(&root, "client1").is_err());
    account.client_id = CLIENT_ID.into();
    account.save(&root, "client1")?;
    let mut legacy = serde_json::to_value(&account.login)?;
    legacy["offline"] = true.into();
    assert!(serde_json::from_value::<Login>(legacy).is_err());
    assert!(Account::load(&root, "client2")?.is_none());
    let read = Account::load(&root, "client1")?.unwrap();
    assert_eq!(read.login.name, "Example");
    assert!(read.due(970));
    assert!(!read.due(100));
    for entry in walkdir::WalkDir::new(root.path())
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
    {
        assert!(!std::fs::read_to_string(entry.path())?.contains("synthetic"));
    }
    read.save(&root, "client2")?;
    Account::clear(&root, "client1")?;
    assert!(Account::load(&root, "client1")?.is_none());
    assert_eq!(
        Account::load(&root, "client2")?.unwrap().refresh_token,
        "synthetic"
    );
    Ok(())
}
#[test]
fn the_public_client_id_is_a_valid_application_uuid() -> Result<()> {
    let id = uuid::Uuid::parse_str(CLIENT_ID)?;
    assert!(!id.is_nil());
    Ok(())
}
