//! Synthetic OAuth and game-service responses. This transport consumes
//! request builders in memory, never connecting to an identity provider.
use super::*;
use std::{cell::RefCell, collections::VecDeque};

const ID: &str = CLIENT_ID;
const ACCOUNT: &str = "ea953eb9938a4d1cb99d87957c4ac77a";

#[test]
fn skin_face_comes_only_from_the_verified_active_texture() {
    let hash = "ce".repeat(32);
    let link = format!("https://textures.minecraft.net/texture/{hash}");
    let skin = |url: &str| {
        active_skin(&json!({"skins":[
        {"state":"INACTIVE","url":"https://textures.minecraft.net/texture/invalid"},
        {"state":"ACTIVE","url":url}]}))
    };
    assert_eq!(skin(&link), Some(hash.clone()));
    assert_eq!(skin(&link.replace("https:", "http:")), Some(hash));
    assert!(skin(&link.replace(".net/", ".net.example.org/")).is_none());
    assert!(skin(&format!("{link}?unexpected")).is_none());
    assert!(skin("data:image/png,no").is_none());
    assert!(active_skin(&json!({"skins":[{"state":"INACTIVE","url":link}]})).is_none());
    assert!(active_skin(&json!({})).is_none());
}
struct Scenario {
    http: Client,
    remaining: RefCell<VecDeque<(&'static str, Value)>>,
    browser: RefCell<Option<(String, String)>>,
}
impl Scenario {
    fn new(rows: Vec<(&'static str, Value)>) -> Result<Self> {
        Ok(Self {
            http: client()?,
            remaining: RefCell::new(rows.into()),
            browser: RefCell::default(),
        })
    }
}
impl Transport for Scenario {
    fn web(&self) -> &Client {
        &self.http
    }
    fn fetch(&self, req: RequestBuilder, job: &Job, _error: &str) -> Result<Value> {
        job.check()?;
        let (step, reply) = self
            .remaining
            .borrow_mut()
            .pop_front()
            .expect("Unexpected provider request");
        let request = req.build()?;
        let url = request.url();
        assert_eq!(url.scheme(), "https");
        assert!(url.query().is_none());
        let data = request
            .body()
            .and_then(|b| b.as_bytes())
            .unwrap_or_default();
        let form = url::form_urlencoded::parse(data).collect::<std::collections::HashMap<_, _>>();
        let expected = match step {
            "browser" | "refresh" => {
                assert_eq!(form["client_id"], ID);
                assert_eq!(form["scope"], "XboxLive.signin offline_access");
                assert!(!form.contains_key("client_secret"));
                if step == "browser" {
                    let (redirect, challenge) =
                        self.browser.borrow_mut().take().expect("Browser opened");
                    assert_eq!(form["grant_type"], "authorization_code");
                    assert_eq!(form["redirect_uri"], redirect);
                    assert_eq!(form["code"], "test+code");
                    assert_eq!(form["code_verifier"].len(), 43);
                    assert_eq!(
                        challenge,
                        base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .encode(Sha256::digest(form["code_verifier"].as_bytes()))
                    );
                } else {
                    assert_eq!(form["grant_type"], "refresh_token");
                    assert_eq!(form["refresh_token"], "test-refresh");
                }
                format!("{OAUTH}/token")
            }
            "xbox" => {
                let body: Value = serde_json::from_slice(data)?;
                assert_eq!(body["Properties"]["RpsTicket"], "d=test-oauth");
                "https://user.auth.xboxlive.com/user/authenticate".into()
            }
            "xsts" => {
                let body: Value = serde_json::from_slice(data)?;
                assert_eq!(body["Properties"]["UserTokens"], json!(["test-xbox"]));
                assert_eq!(body["RelyingParty"], "rp://api.minecraftservices.com/");
                "https://xsts.auth.xboxlive.com/xsts/authorize".into()
            }
            "game" => {
                assert_eq!(
                    serde_json::from_slice::<Value>(data)?["identityToken"],
                    "XBL3.0 x=321;test-xsts"
                );
                "https://api.minecraftservices.com/authentication/login_with_xbox".into()
            }
            "ownership" => {
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.headers()["authorization"], "Bearer test-game");
                "https://api.minecraftservices.com/entitlements/mcstore".into()
            }
            "profile" => {
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.headers()["authorization"], "Bearer test-game");
                "https://api.minecraftservices.com/minecraft/profile".into()
            }
            _ => panic!("Unknown scenario step"),
        };
        assert_eq!(url.as_str(), expected);
        Ok(reply)
    }
}
fn exchange_steps(id: &'static str) -> Vec<(&'static str, Value)> {
    vec![
        ("xbox", json!({"Token":"test-xbox"})),
        (
            "xsts",
            json!({"Token":"test-xsts","DisplayClaims":{"xui":[{"uhs":"321","xid":"1234"}]}}),
        ),
        (
            "game",
            json!({"access_token":"test-game","expires_in":86400}),
        ),
        ("ownership", json!({"items":[{"name":"game_minecraft"}]})),
        (
            "profile",
            json!({"id":id,"name":"TestPlayer","skins":[{"state":"ACTIVE","url":format!("https://textures.minecraft.net/texture/{}","ca".repeat(32))}]}),
        ),
    ]
}
mod browser;

#[cfg(feature = "desktop")]
#[test]
fn saved_login_stalled_request_is_cancellable_and_records_only_stage_timing() -> Result<()> {
    use std::{io::Read, net::TcpListener, sync::mpsc, thread, time::Instant};
    crate::net::tls_provider();
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/private-marker", listener.local_addr()?);
    let (connected, ready) = mpsc::channel();
    let (stop, wait) = mpsc::channel();
    let server = thread::spawn(move || -> Result<()> {
        let (mut socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        assert_ne!(socket.read(&mut [0; 2048])?, 0);
        connected.send(())?;
        let _ = wait.recv_timeout(Duration::from_secs(4));
        Ok(())
    });
    let job = Job::observed();
    let work = job.clone();
    let request = thread::spawn(move || {
        stage(&work, "Microsoft", "refresh");
        http.fetch(
            http.post(url).bearer_auth("sample-credential"),
            &work,
            "Checking session",
        )
    });
    ready.recv_timeout(Duration::from_secs(3))?;
    let started = Instant::now();
    assert!(job.request_cancel());
    let result = request.join().unwrap();
    let _ = stop.send(());
    server.join().unwrap()?;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(
        result
            .unwrap_err()
            .root_cause()
            .to_string()
            .contains("cancelled")
    );
    let facts = job.facts();
    assert!(facts.get("microsoftRefreshMs").is_some_and(Value::is_u64));
    let info = serde_json::to_string(&facts)?;
    assert!(!info.contains("private-marker") && !info.contains("sample-credential"));
    Ok(())
}

#[test]
fn only_minecraft_exchange_denials_report_a_fixed_private_reason() -> Result<()> {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    crate::net::tls_provider();
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    let invalid = r#"{"errorMessage":"Invalid app registration, see private-marker","access_token":"private-marker"}"#;
    for (status, error, body, _reason, visible) in [
        (
            403,
            GAME_ERROR,
            invalid,
            Some("invalid_app_registration"),
            "app registration",
        ),
        (
            403,
            GAME_ERROR,
            "<html>The request is blocked. private-marker</html>",
            Some("request_blocked"),
            "blocked",
        ),
        (
            403,
            GAME_ERROR,
            "<html>private-marker</html>",
            Some("html_response"),
            "unexpected web page",
        ),
        (
            403,
            GAME_ERROR,
            r#"{"error":"private-marker"}"#,
            Some("other_json"),
            "denied sign-in",
        ),
        (
            403,
            GAME_ERROR,
            "private-marker",
            Some("unknown"),
            "denied sign-in",
        ),
        (
            403,
            "Xbox Live authorization failed",
            invalid,
            None,
            "Xbox Live authorization failed (403)",
        ),
        (
            401,
            GAME_ERROR,
            invalid,
            None,
            "authorize this application (401)",
        ),
    ] {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let addr = server.local_addr()?;
        let worker = thread::spawn(move || -> Result<()> {
            let (mut socket, _) = server.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            assert_ne!(socket.read(&mut [0; 2048])?, 0);
            write!(
                socket,
                "HTTP/1.1 {status} Denied\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )?;
            Ok(())
        });
        let job = Job::observed();
        let error = http
            .fetch(http.post(format!("http://{addr}/")), &job, error)
            .unwrap_err();
        worker.join().unwrap()?;
        assert!(error.to_string().contains(visible));
        assert!(!format!("{error:?}").contains("private-marker"));
        #[cfg(feature = "desktop")]
        {
            let facts = job.facts();
            assert_eq!(facts["httpStatus"], status);
            assert_eq!(
                facts.get("minecraftReason").and_then(Value::as_str),
                _reason
            );
            assert!(!format!("{facts:?}").contains("private-marker"));
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn refresh_persists_only_the_original_account_and_survives_a_missing_replacement_token()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Root::open(temp.path())?;
    let job = Job::default();
    let mut account = exchange(
        &job,
        &Scenario::new(exchange_steps(ACCOUNT))?,
        ID,
        "test-oauth",
        "test-refresh",
    )?;
    account.expires_at = 1;
    account.save(&root, "guest")?;
    for (id, success) in [("6bf51020e44f43a8bc083b6e605630f4", false), (ACCOUNT, true)] {
        let mut steps = vec![("refresh", json!({"access_token":"test-oauth"}))];
        steps.extend(exchange_steps(id));
        let flow = Scenario::new(steps)?;
        assert_eq!(
            account.verify_with(&flow, &root, "guest", &job).is_ok(),
            success
        );
        assert!(flow.remaining.borrow().is_empty());
        let stored = Account::load(&root, "guest")?.unwrap();
        assert_eq!(stored.login.uuid, Uuid::parse_str(ACCOUNT)?);
        assert_eq!(stored.skin, Some("ca".repeat(32)));
        assert_eq!(stored.refresh_token, "test-refresh");
        assert_eq!(stored.due(Utc::now().timestamp()), !success);
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn a_current_login_rechecks_ownership_and_cannot_change_players() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let mut account = test_account();
    let id = account.login.uuid;
    account.save(&root, "play")?;

    let revoked = Scenario::new(vec![("ownership", json!({"items":[]}))])?;
    let failure = account
        .verify_with(&revoked, &root, "play", &Job::default())
        .unwrap_err();
    assert!(failure.to_string().contains("license"));
    assert!(revoked.remaining.borrow().is_empty());

    for (uuid, ok) in [(Uuid::new_v4(), false), (id, true)] {
        let check = Scenario::new(vec![
            ("ownership", json!({"items":[{"name":"product_minecraft"}]})),
            (
                "profile",
                json!({"id":uuid.simple().to_string(),"name":"NewName","skins":[{"state":"ACTIVE","url":format!("https://textures.minecraft.net/texture/{}","fe".repeat(32))}]}),
            ),
        ])?;
        assert_eq!(
            account
                .verify_with(&check, &root, "play", &Job::default())
                .is_ok(),
            ok
        );
        assert!(check.remaining.borrow().is_empty());
        let stored = Account::load(&root, "play")?.unwrap();
        assert_eq!(stored.login.uuid, id);
        assert_eq!(stored.login.name, if ok { "NewName" } else { "TestPlayer" });
        assert_eq!(stored.skin, ok.then(|| "fe".repeat(32)));
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn old_or_copied_credentials_do_not_sign_in_a_different_client() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = Root::open(tmp.path())?;
    let account = test_account();
    account.save(&root, "original")?;
    let other = path(&root, "other")?;
    fs::copy(path(&root, "original")?, &other)?;
    assert!(Account::load(&root, "other")?.is_none());
    let legacy = json!({"version":1,"account":protect(&serde_json::to_string(&account)?)?});
    write_json(&other, &legacy)?;
    assert!(Account::load(&root, "other")?.is_none());
    assert_eq!(read_json::<Value>(&other)?, legacy);
    assert!(Account::load(&root, "original")?.is_some());
    Ok(())
}

#[test]
fn java_ownership_is_required_before_fetching_the_player_profile() -> Result<()> {
    for items in [
        json!([]),
        json!(null),
        json!([{"name":"game_minecraft_bedrock"}]),
        json!([{"name":"other"}]),
        json!([{"name":""}]),
        json!([{"name":"product_minecraft_bedrock"}]),
    ] {
        let mut flow = exchange_steps(ACCOUNT);
        flow[3].1 = json!({"items":items});
        let script = Scenario::new(flow)?;
        let job = Job::observed();
        let error = exchange(&job, &script, ID, "test-oauth", "test-refresh")
            .err()
            .expect("Unlicensed user");
        assert!(error.to_string().contains("Java Edition"));
        assert_eq!(script.remaining.borrow().len(), 1);
        #[cfg(feature = "desktop")]
        {
            let facts = job.facts();
            assert_eq!(facts["step"], "ownership");
            assert!(!format!("{facts:?}").contains("test-"));
        }
    }
    for entitlement in ["product_minecraft", "game_minecraft"] {
        let mut flow = exchange_steps(ACCOUNT);
        flow[3].1 = json!({"items":[{"name":"other"},{"name":entitlement}]});
        let script = Scenario::new(flow)?;
        exchange(&Job::default(), &script, ID, "test-oauth", "test-refresh")?;
        assert!(script.remaining.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn incomplete_or_invalid_accounts_are_never_accepted() -> Result<()> {
    for (index, field, value) in [
        (2, "expires_in", json!(0)),
        (2, "access_token", json!("0")),
        (4, "name", json!("Invalid Name")),
        (4, "id", json!(Uuid::nil())),
        (4, "id", json!("incomplete")),
        (4, "name", json!("")),
    ] {
        let mut flow = exchange_steps(ACCOUNT);
        flow[index].1[field] = value;
        let script = Scenario::new(flow)?;
        assert!(exchange(&Job::default(), &script, ID, "test-oauth", "test-refresh").is_err());
    }
    Ok(())
}
