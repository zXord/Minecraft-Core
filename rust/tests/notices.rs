use anyhow::Result;
use minecraft_core::{
    packs::notices::{Change, Inbox, Release, Watch},
    storage::Root,
};

fn release(id: &str, seconds: i64) -> Release {
    Release {
        id: id.into(),
        version: format!("v{id}"),
        published: seconds,
        preview: false,
        assets: Some("first".into()),
        complete: true,
    }
}
fn watch() -> Watch {
    Watch {
        server: "s".into(),
        identity: "abc".into(),
        installed: release("1", 100),
    }
}

#[test]
fn pack_notices_are_persistent_deduplicated_and_never_offer_an_older_release() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let store = Inbox::open(&root)?;
    let pack = watch();
    assert!(store.due(&pack, 200));
    assert!(store.record(&pack, Some(release("1", 100)), 200)?.is_none());
    assert!(!store.due(&pack, 201));
    assert!(store.due(&pack, 190));
    assert!(store.due(&pack, 200 + 14 * 3600));
    assert!(store.record(&pack, Some(release("0", 80)), 230)?.is_none());
    let next = store.record(&pack, Some(release("2", 190)), 280)?.unwrap();
    assert_eq!(next.change, Change::Update);
    assert!(store.record(&pack, Some(release("2", 190)), 300)?.is_none());
    assert_eq!(store.list().len(), 1);
    let reopened = Inbox::open(&root)?;
    assert_eq!(reopened.unread(), 1);
    reopened.read(&next.id)?;
    assert_eq!(Inbox::open(&root)?.unread(), 0);
    assert_eq!(reopened.list().len(), 1);
    assert!(
        reopened
            .record(&pack, Some(release("2", 190)), 310)?
            .is_none()
    );
    let mut changed = release("2", 190);
    changed.assets = Some("different".into());
    assert_eq!(
        reopened.record(&pack, Some(changed), 315)?.unwrap().change,
        Change::Changed
    );
    let mut missing = release("3", 320);
    missing.complete = false;
    assert_eq!(
        reopened.record(&pack, Some(missing), 325)?.unwrap().change,
        Change::SelectAsset
    );
    let replacement = Watch {
        identity: "def".into(),
        ..pack
    };
    assert!(reopened.due(&replacement, 326));
    Ok(())
}

#[test]
fn stable_packs_skip_prereleases_and_provider_failures_back_off_without_losing_state() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let store = Inbox::open(&Root::open(temp.path())?)?;
    let mut pack = watch();
    let mut preview = release("2", 150);
    preview.preview = true;
    assert!(store.record(&pack, Some(preview.clone()), 200)?.is_none());
    store.failed(&pack, 300)?;
    assert!(!store.due(&pack, 301));
    assert!(store.due(&pack, 1201));
    store.failed(&pack, 1300)?;
    assert!(!store.due(&pack, 2201));
    assert!(store.due(&pack, 3100));
    assert_eq!(store.unread(), 0);
    pack.installed.preview = true;
    assert_eq!(
        store.record(&pack, Some(preview), 4000)?.unwrap().change,
        Change::Prerelease
    );
    assert_eq!(store.unread(), 1);
    Ok(())
}
