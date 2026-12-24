//! OAuth for a native public client. The only data put in the browser are
//! the public authorization request, an opaque state and an S256 challenge.
//! Microsoft returns a short-lived code to this one local sign-in attempt.
use super::*;
use axum::{
    Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, Method, StatusCode, header::HOST},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
struct Reply {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

struct Listener {
    host: String,
    state: String,
    sender: Mutex<Option<oneshot::Sender<Result<String>>>>,
}

async fn receive(
    State(listener): State<Arc<Listener>>,
    method: Method,
    headers: HeaderMap,
    query: Result<Query<Reply>, QueryRejection>,
) -> Response {
    let invalid = || {
        (
            StatusCode::BAD_REQUEST,
            "Invalid sign-in response. Return to Core Launcher.",
        )
            .into_response()
    };
    let Ok(Query(reply)) = query else {
        return invalid();
    };
    if method != Method::GET
        || headers.get_all(HOST).iter().count() != 1
        || headers[HOST] != listener.host
        || !bool::from(reply.state.as_bytes().ct_eq(listener.state.as_bytes()))
    {
        return invalid();
    }
    let result = match (reply.code, reply.error) {
        (Some(code), None)
            if (1..=8192).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            Ok(code)
        }
        (None, Some(e)) if e == "access_denied" => Err(anyhow::anyhow!("Sign-in cancelled")),
        (None, Some(e)) if !e.is_empty() => Err(anyhow::anyhow!(
            "Microsoft couldn’t finish sign-in. Please try again."
        )),
        _ => return invalid(),
    };
    let Some(sender) = listener
        .sender
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return StatusCode::GONE.into_response();
    };
    if sender.send(result).is_err() {
        return StatusCode::GONE.into_response();
    }
    // A fixed page, with no external resources or dynamic data. Remove the
    // single-use code from the current history entry as soon as it loads.
    const CLEAN: &str = "history.replaceState(null,'','/')";
    let script = STANDARD.encode(Sha256::digest(CLEAN));
    ([
        ("cache-control","no-store".to_string()),
        ("referrer-policy","no-referrer".into()),
        ("x-content-type-options","nosniff".into()),
        ("content-security-policy",format!("default-src 'none'; script-src 'sha256-{script}'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")),
    ],Html(format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>Core Launcher</title>
<script>{CLEAN}</script><style>body{{background:#111923;color:#f3f6fa;font:17px system-ui;margin:18vh auto;padding:1.5em;max-width:34em}}strong{{color:#9ce6cc}}h1{{font-size:1.75em}}</style>
<strong>Core Launcher</strong><h1>Return to the launcher</h1><p>Check the result in Core Launcher. You can close this tab.</p></html>"#))).into_response()
}

fn fresh_token() -> Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Could not start a secure sign-in"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

struct Grant {
    redirect: String,
    code: String,
    verifier: String,
}

async fn authorize(job: &Job, open: impl FnOnce(String), timeout: Duration) -> Result<Grant> {
    job.check()?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .context("Could not open the local Microsoft sign-in callback")?;
    let port = listener.local_addr()?.port();
    let host = format!("localhost:{port}");
    let redirect = format!("http://{host}/");
    let verifier = fresh_token()?;
    let state = fresh_token()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let mut url = url::Url::parse(&format!("{OAUTH}/authorize"))?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", CLIENT_ID),
        ("response_type", "code"),
        ("response_mode", "query"),
        ("scope", SCOPE),
        ("redirect_uri", &redirect),
        ("prompt", "select_account"),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    let (sender, callback) = oneshot::channel();
    let handler = Router::new()
        .route("/", get(receive))
        .with_state(Arc::new(Listener {
            host,
            state,
            sender: Mutex::new(Some(sender)),
        }));
    let shutdown = CancellationToken::new();
    let server = axum::serve(listener, handler)
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .into_future();
    tokio::pin!(server);
    job.check()?;
    open(url.into());
    let result = tokio::select! {
        biased;
        _=job.cancelled()=>bail!("Operation cancelled"),
        _=tokio::time::sleep(timeout)=>bail!("Sign-in timed out. Please try again."),
        _=&mut server=>bail!("Microsoft sign-in stopped. Please try again."),
        code=callback=>code.context("The sign-in window closed")?,
    };
    // Flush the browser response without letting a second, idle connection
    // keep the listener or the worker alive indefinitely.
    shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_millis(350), server).await;
    job.check()?;
    Ok(Grant {
        redirect,
        code: result?,
        verifier,
    })
}

pub(super) fn sign_in_with(
    transport: &impl Transport,
    job: &Job,
    open: impl FnOnce(String),
) -> Result<Account> {
    ensure!(
        Uuid::parse_str(CLIENT_ID).is_ok_and(|id| !id.is_nil()),
        "Invalid application ID. Contact the launcher developer."
    );
    stage(job, "Microsoft", "browser");
    let timeout = if cfg!(test) {
        Duration::from_secs(12)
    } else {
        Duration::from_secs(600)
    };
    let grant = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(authorize(job, open, timeout))?;
    job.check()?;
    stage(job, "Microsoft", "token");
    let data = transport.fetch(
        transport.web().post(format!("{OAUTH}/token")).form(&[
            ("client_id", CLIENT_ID),
            ("scope", SCOPE),
            ("redirect_uri", &grant.redirect),
            ("grant_type", "authorization_code"),
            ("code", &grant.code),
            ("code_verifier", &grant.verifier),
        ]),
        job,
        "Microsoft could not complete sign-in. Please try again.",
    )?;
    job.check()?;
    exchange(
        job,
        transport,
        CLIENT_ID,
        required(&data, "access_token")?,
        required(&data, "refresh_token")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_closes_the_browser_callback() -> Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut port = None;
        let error = runtime
            .block_on(authorize(
                &Job::default(),
                |url| {
                    let address = url::Url::parse(&url)
                        .unwrap()
                        .query_pairs()
                        .find(|(k, _)| k == "redirect_uri")
                        .unwrap()
                        .1
                        .into_owned();
                    port = url::Url::parse(&address).unwrap().port();
                },
                Duration::from_millis(20),
            ))
            .err()
            .unwrap();
        assert!(error.to_string().contains("timed out"));
        assert!(
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port.unwrap())).is_ok()
        );
        Ok(())
    }
}
