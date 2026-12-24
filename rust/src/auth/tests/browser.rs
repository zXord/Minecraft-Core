use super::*;
use std::collections::HashMap;
use std::thread;
use url::Url;

fn start(url: &str) -> (String, String, String) {
    let url = Url::parse(url).unwrap();
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://login.microsoftonline.com"
    );
    assert_eq!(url.path(), "/consumers/oauth2/v2.0/authorize");
    let params = url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(params["client_id"], ID);
    assert_eq!(params["prompt"], "select_account");
    assert_eq!(params["scope"], SCOPE);
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["state"].len(), 43);
    assert_eq!(params["code_challenge"].len(), 43);
    assert_ne!(params["code_challenge"], params["state"]);
    assert!(!params.contains_key("code_verifier"));
    assert!(!params.contains_key("client_secret"));
    let redirect = Url::parse(&params["redirect_uri"]).unwrap();
    assert_eq!(redirect.host_str(), Some("localhost"));
    assert_eq!(redirect.scheme(), "http");
    assert_eq!(redirect.path(), "/");
    assert!(redirect.port().is_some_and(|p| p > 1024));
    (
        params["redirect_uri"].to_string(),
        params["state"].to_string(),
        params["code_challenge"].to_string(),
    )
}

fn local() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap()
}

#[test]
fn browser_code_has_one_owner_and_keys_never_appear_in_the_page_or_logs() -> Result<()> {
    let mut flow = vec![(
        "browser",
        json!({"access_token":"test-oauth","refresh_token":"test-refresh"}),
    )];
    flow.extend(exchange_steps(ACCOUNT));
    let script = Scenario::new(flow)?;
    let job = Job::observed();
    let mut client = None;
    let account = sign_in_with(&script, &job, |url| {
        let (redirect, state, proof) = start(&url);
        *script.browser.borrow_mut() = Some((redirect.clone(), proof));
        client = Some(thread::spawn(move || {
            let http = local();
            let valid = format!("{redirect}?state={state}&code=test%2Bcode");
            for req in [
                http.get(format!("{redirect}?code=test")),
                http.get(format!("{redirect}?state=wrong&code=test")),
                http.get(format!("{redirect}?state={state}")),
                http.get(format!("{valid}&state={state}")),
                http.get(format!("{valid}&code=other")),
                http.get(format!("{valid}&error=access_denied")),
                http.get(format!("{redirect}favicon.ico?state={state}&code=test")),
                http.get(&valid).header("host", "unrelated.example"),
                http.head(&valid),
                http.post(&valid),
            ] {
                assert!(req.send().unwrap().status().is_client_error());
            }
            let result = http.get(valid).send().unwrap();
            assert_eq!(result.status(), 200);
            assert_eq!(result.headers()["cache-control"], "no-store");
            assert_eq!(result.headers()["referrer-policy"], "no-referrer");
            let html = result.text().unwrap();
            assert!(!html.contains("test") && !html.contains(&state));
            assert!(html.contains("Core Launcher"));
            redirect
        }));
    })?;
    let redirect = client.unwrap().join().unwrap();
    assert!(local().get(redirect).send().is_err());
    assert_eq!(account.login.name, "TestPlayer");
    assert_eq!(account.login.access_token, "test-game");
    assert_eq!(account.login.xuid, "1234");
    assert_eq!(account.refresh_token, "test-refresh");
    assert!(!account.due(Utc::now().timestamp()));
    assert!(script.remaining.borrow().is_empty());
    #[cfg(feature = "desktop")]
    assert!(!format!("{:?}", job.facts()).contains("test"));
    Ok(())
}

#[test]
fn declined_or_cancelled_sign_in_never_reaches_the_token_endpoint() -> Result<()> {
    let script = Scenario::new(vec![])?;
    let mut browser = None;
    let denied = sign_in_with(&script, &Job::default(), |url| {
        let (redirect, state, _) = start(&url);
        browser = Some(thread::spawn(move || {
            let response = local()
                .get(format!(
                    "{redirect}?state={state}&error=access_denied&error_description=private"
                ))
                .send()
                .unwrap();
            assert!(!response.text().unwrap().contains("private"));
        }));
    })
    .err()
    .unwrap();
    browser.unwrap().join().unwrap();
    assert_eq!(denied.to_string(), "Sign-in cancelled");
    let mut previous = None;
    for _ in 0..2 {
        let job = Job::default();
        let mut link = None;
        let cancelled = sign_in_with(&script, &job, |url| {
            let (redirect, state, proof) = start(&url);
            if let Some((old_state, old_proof)) = previous.take() {
                assert_ne!(state, old_state);
                assert_ne!(proof, old_proof);
            }
            previous = Some((state, proof));
            link = Some(redirect);
            job.cancel();
        })
        .err()
        .unwrap();
        assert_eq!(cancelled.to_string(), "Operation cancelled");
        assert!(local().get(link.unwrap()).send().is_err());
        assert!(sign_in_with(&script, &job, |_| panic!("Cancelled before opening")).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "Contacts the public Microsoft authorization endpoint anonymously. No browser, cookies, credentials or consent."]
fn registered_client_reaches_microsoft_account_selection() -> Result<()> {
    let job = Job::default();
    let mut link = None;
    let _ = sign_in(&job, |url| {
        link = Some(url);
        job.cancel();
    });
    let url = link.context("No browser request generated")?;
    let _ = start(&url);
    let response = reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?
        .get(url)
        .send()
        .map_err(reqwest::Error::without_url)?;
    if response.status().is_redirection() {
        let target = Url::parse(response.headers()["location"].to_str()?)?;
        ensure!(
            target.scheme() == "https"
                && matches!(
                    target.host_str(),
                    Some("login.live.com" | "login.microsoftonline.com" | "login.microsoft.com")
                ),
            "Unexpected Microsoft sign-in destination"
        );
        ensure!(
            !target.query_pairs().any(|(k, _)| k == "error"),
            "Microsoft rejected the authorization request"
        );
        println!("Microsoft returned a redirect to the personal account sign-in service");
    } else {
        ensure!(
            response.status().is_success(),
            "Microsoft authorization failed (HTTP {})",
            response.status().as_u16()
        );
        let page = response.text().map_err(reqwest::Error::without_url)?;
        ensure!(
            !page.contains("AADSTS")
                && (page.contains("Sign in") || page.contains("Pick an account")),
            "Microsoft did not return the account picker"
        );
        println!("Microsoft returned the sign-in page");
    }
    Ok(())
}
