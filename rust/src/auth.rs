use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub name: String,
    pub uuid: Uuid,
    pub access_token: String,
    pub xuid: String,
}
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::Digest;

impl Login {
    pub(crate) fn require_online(&self) -> Result<()> {
        ensure!(
            !self.uuid.is_nil()
                && crate::players::valid_name(&self.name)
                && !self.access_token.trim().is_empty()
                && self.access_token.trim() != "0",
            "Sign in with Microsoft to play Java Edition."
        );
        Ok(())
    }
}

#[cfg(windows)]
fn dpapi(bytes: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let blob = |value: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: value.len() as u32,
        pbData: value.as_ptr().cast_mut(),
    };
    ensure!(
        !bytes.is_empty() && bytes.len() < 1024 * 1024,
        "Invalid credential length"
    );
    let purpose = blob(b"com.minecraft-core.app/native/v1");
    let input = blob(bytes);
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both input buffers remain live throughout this synchronous call.
    // The output buffer is copied before being released with LocalFree.
    unsafe {
        let result = if seal {
            CryptProtectData(
                &input,
                null(),
                &purpose,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &purpose,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if result == 0 || out.pbData.is_null() {
            bail!("Windows could not open the credential for this user");
        }
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let data = buf.to_vec();
        buf.fill(0);
        LocalFree(out.pbData.cast());
        Ok(data)
    }
}

#[cfg(not(windows))]
fn dpapi(_: &[u8], _: bool) -> Result<Vec<u8>> {
    bail!("Windows user storage is required")
}

pub fn protect(text: &str) -> Result<String> {
    Ok(format!(
        "dpapi:1:{}",
        STANDARD.encode(dpapi(text.as_bytes(), true)?)
    ))
}

pub fn unprotect(data: &str) -> Result<String> {
    let encoded = data
        .strip_prefix("dpapi:1:")
        .context("Sign in or pair again to use this credential in the native app")?;
    Ok(String::from_utf8(dpapi(
        &STANDARD.decode(encoded)?,
        false,
    )?)?)
}

use crate::storage::Root;

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub login: Login,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    pub refresh_token: String,
    pub expires_at: i64,
    pub client_id: String,
}
use crate::{
    job::Job,
    net::{USER_AGENT, read_transfer, transfer::send},
    storage::{read_json, write_json},
};
use chrono::Utc;
use reqwest::{Client, RequestBuilder, redirect::Policy};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{fs, path::PathBuf, time::Duration};

const OAUTH: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SCOPE: &str = "XboxLive.signin offline_access";
const GAME_ERROR: &str = "Minecraft could not authorize this application";
// The registration ID of Core Launcher's public desktop client. Forks can
// supply their own at build time. Never read an ID from the running process.
pub const CLIENT_ID: &str = match option_env!("MINECRAFT_CORE_MS_CLIENT_ID") {
    Some(id) if !id.is_empty() => id,
    _ => "dfe3604b-a6eb-4823-afd0-ce2ccc5b8396",
};
mod browser;
mod denial;
use browser::sign_in_with;

fn path(root: &Root, id: &str) -> Result<PathBuf> {
    let key = hex::encode(Sha256::digest(id.as_bytes()));
    root.dir("accounts")?.child(&format!("{key}.json"))
}

impl Account {
    pub fn save(&self, root: &Root, id: &str) -> Result<()> {
        self.validate()?;
        let data = protect(&serde_json::to_string(&(id, self))?)?;
        write_json(&path(root, id)?, &json!({"version":2,"account":data}))
    }
    fn validate(&self) -> Result<()> {
        self.login.require_online()?;
        ensure!(
            !self.refresh_token.trim().is_empty() && self.client_id == CLIENT_ID,
            "Sign in again with Core Launcher."
        );
        Ok(())
    }
    pub fn load(root: &Root, id: &str) -> Result<Option<Self>> {
        let file = path(root, id)?;
        if !file.try_exists()? {
            return Ok(None);
        }
        let value: Value = read_json(&file)?;
        // Old previews did not verify an entitlement. Leave their encrypted
        // files intact until a fresh sign-in replaces them.
        if value["version"] == 1 {
            return Ok(None);
        }
        ensure!(value["version"] == 2, "Unknown saved account format");
        let raw = unprotect(
            value["account"]
                .as_str()
                .context("Missing stored account")?,
        )?;
        let (owner, account): (String, Self) = serde_json::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("Could not read the saved login. Sign in again."))?;
        if owner != id || account.validate().is_err() {
            return Ok(None);
        }
        Ok(Some(account))
    }
    pub fn clear(root: &Root, id: &str) -> Result<()> {
        let file = path(root, id)?;
        if file.try_exists()? {
            fs::remove_file(file)?;
        }
        Ok(())
    }
    pub fn due(&self, now: i64) -> bool {
        self.expires_at <= now.saturating_add(120)
    }
    pub fn refresh(&mut self, profile: &Root, id: &str, job: &Job) -> Result<()> {
        job.check()?;
        self.validate()?;
        if !self.due(Utc::now().timestamp()) {
            return Ok(());
        }
        self.refresh_with(&client()?, profile, id, job)
    }
    /// Reconfirm the license and profile for play or reuse in another client.
    /// A token refresh already includes both calls.
    pub(crate) fn verify(&mut self, profile: &Root, id: &str, job: &Job) -> Result<()> {
        self.verify_with(&client()?, profile, id, job)
    }
    fn verify_with(
        &mut self,
        transport: &impl Transport,
        profile: &Root,
        id: &str,
        job: &Job,
    ) -> Result<()> {
        self.validate()?;
        job.check()?;
        if self.due(Utc::now().timestamp()) {
            return self.refresh_with(transport, profile, id, job);
        }
        let (uuid, name, skin) = java_identity(transport, job, &self.login.access_token)?;
        ensure!(
            uuid == self.login.uuid,
            "Different Minecraft profile. Sign in again."
        );
        if self.login.name != name || self.skin != skin {
            self.login.name = name;
            self.skin = skin;
            job.check()?;
            self.save(profile, id)?;
        }
        Ok(())
    }
    fn refresh_with(
        &mut self,
        transport: &impl Transport,
        profile: &Root,
        id: &str,
        job: &Job,
    ) -> Result<()> {
        job.check()?;
        self.validate()?;
        stage(job, "Microsoft", "refresh");
        let web = transport.web();
        let response = transport.fetch(
            web.post(format!("{OAUTH}/token")).form(&[
                ("client_id", self.client_id.as_str()),
                ("grant_type", "refresh_token"),
                ("refresh_token", self.refresh_token.as_str()),
                ("scope", SCOPE),
            ]),
            job,
            "Microsoft session expired. Sign in again.",
        )?;
        let refresh = response["refresh_token"]
            .as_str()
            .unwrap_or(&self.refresh_token);
        let account = exchange(
            job,
            transport,
            &self.client_id,
            required(&response, "access_token")?,
            refresh,
        )?;
        job.check()?;
        ensure!(
            account.login.uuid == self.login.uuid,
            "Different Microsoft account. Sign in again."
        );
        account.save(profile, id)?;
        *self = account;
        Ok(())
    }
}

fn required<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Incomplete sign-in response")
}
fn client() -> Result<Client> {
    crate::net::tls_provider();
    Ok(Client::builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .redirect(Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}
trait Transport {
    fn web(&self) -> &Client;
    fn fetch(&self, request: RequestBuilder, job: &Job, error: &str) -> Result<Value>;
}
impl Transport for Client {
    fn web(&self) -> &Client {
        self
    }
    fn fetch(&self, request: RequestBuilder, job: &Job, error: &str) -> Result<Value> {
        #[cfg(feature = "desktop")]
        let started = std::time::Instant::now();
        let result = identity_response(request, job, error);
        #[cfg(feature = "desktop")]
        {
            // Only fixed stage names and durations, including timeouts and
            // cancellations. Do not log addresses, headers or responses.
            let fields = job.facts();
            let key = match (
                fields.get("provider").and_then(Value::as_str),
                fields.get("step").and_then(Value::as_str),
            ) {
                (Some("Microsoft"), Some("refresh")) => "microsoftRefreshMs",
                (Some("Xbox"), Some("sign-in")) => "xboxSignInMs",
                (Some("Xbox"), Some("authorization")) => "xboxAccessMs",
                (Some("Minecraft"), Some("sign-in")) => "minecraftSignInMs",
                (Some("Minecraft"), Some("ownership")) => "ownershipMs",
                (Some("Minecraft"), Some("profile")) => "playerProfileMs",
                _ => return result,
            };
            job.annotate(json!({(key): started.elapsed().as_millis()}));
        }
        result
    }
}

fn identity_response(request: RequestBuilder, job: &Job, error: &str) -> Result<Value> {
    let response = send(request, job).with_context(|| error.to_owned())?;
    let status = response.status();
    if !status.is_success() {
        #[cfg(feature = "desktop")]
        job.annotate(json!({"httpStatus":status.as_u16()}));
        if status == reqwest::StatusCode::FORBIDDEN && error == GAME_ERROR {
            return Err(denial::minecraft_sign_in(response, job));
        }
        bail!("{error} ({})", status.as_u16());
    }
    // Never attach an identity provider's response payload or OAuth error description to a log.
    serde_json::from_slice(&read_transfer(response, 1 << 20)?)
        .map_err(|_| anyhow::anyhow!("Invalid sign-in response"))
}

fn stage(job: &Job, provider: &'static str, step: &'static str) {
    #[cfg(feature = "desktop")]
    job.annotate(json!({"provider":provider,"step":step}));
    #[cfg(not(feature = "desktop"))]
    let _ = (job, provider, step);
}

/// Retain only a texture identifier. The image loader constructs its own
/// HTTPS request and never sees account credentials or a profile-supplied URL.
pub(crate) fn skin_id(url: &str) -> Option<&str> {
    let hash = url
        .strip_prefix("https://textures.minecraft.net/texture/")
        .or_else(|| url.strip_prefix("http://textures.minecraft.net/texture/"))?;
    ((32..=64).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

fn active_skin(profile: &Value) -> Option<String> {
    profile["skins"]
        .as_array()?
        .iter()
        .filter(|v| v["state"] == "ACTIVE")
        .find_map(|v| skin_id(v["url"].as_str()?).map(str::to_string))
}

fn java_identity(
    transport: &impl Transport,
    job: &Job,
    mc: &str,
) -> Result<(Uuid, String, Option<String>)> {
    job.check()?;
    ensure!(
        !mc.trim().is_empty() && mc != "0",
        "Invalid Minecraft session. Sign in again."
    );
    let web = transport.web();
    stage(job, "Minecraft", "ownership");
    let license = transport.fetch(
        web.get("https://api.minecraftservices.com/entitlements/mcstore")
            .bearer_auth(mc),
        job,
        "Could not verify Java Edition ownership. Sign in again.",
    )?;
    let items = license["items"]
        .as_array()
        .context("Could not verify Java Edition ownership.")?;
    ensure!(
        items.iter().any(|item| matches!(
            item["name"].as_str(),
            Some("game_minecraft" | "product_minecraft")
        )),
        "This account has no verified Java Edition license. Try the account you play with."
    );
    job.check()?;
    stage(job, "Minecraft", "profile");
    let profile = transport.fetch(
        web.get("https://api.minecraftservices.com/minecraft/profile")
            .bearer_auth(mc),
        job,
        "Could not load your Java Edition profile. Set up a player name in the official launcher.",
    )?;
    let uuid = Uuid::parse_str(required(&profile, "id")?)
        .map_err(|_| anyhow::anyhow!("Invalid Java Edition profile"))?;
    let name = required(&profile, "name")?;
    ensure!(
        !uuid.is_nil() && crate::players::valid_name(name),
        "Invalid Java Edition profile"
    );
    job.check()?;
    Ok((uuid, name.to_owned(), active_skin(&profile)))
}

fn exchange(
    job: &Job,
    transport: &impl Transport,
    client_id: &str,
    access: &str,
    refresh: &str,
) -> Result<Account> {
    let web = transport.web();
    let request = |builder, error: &str| transport.fetch(builder, job, error);
    ensure!(
        !access.trim().is_empty() && !refresh.trim().is_empty(),
        "Incomplete Microsoft session"
    );
    stage(job, "Xbox", "sign-in");
    let xbl=request(web.post("https://user.auth.xboxlive.com/user/authenticate").header("x-xbl-contract-version","1").json(&json!({
        "Properties":{"AuthMethod":"RPS","SiteName":"user.auth.xboxlive.com","RpsTicket":format!("d={access}")},
        "RelyingParty":"http://auth.xboxlive.com","TokenType":"JWT"
    })),"Could not sign in to Xbox Live")?;
    stage(job, "Xbox", "authorization");
    let xsts = request(
        web.post("https://xsts.auth.xboxlive.com/xsts/authorize")
            .json(&json!({
                "Properties":{"SandboxId":"RETAIL","UserTokens":[required(&xbl,"Token")?]},
                "RelyingParty":"rp://api.minecraftservices.com/","TokenType":"JWT"
            })),
        "Xbox Live authorization failed. Check your Xbox profile.",
    )?;
    let user = &xsts["DisplayClaims"]["xui"][0];
    let identity = format!(
        "XBL3.0 x={};{}",
        required(user, "uhs")?,
        required(&xsts, "Token")?
    );
    stage(job, "Minecraft", "sign-in");
    let token = request(
        web.post("https://api.minecraftservices.com/authentication/login_with_xbox")
            .json(&json!({"identityToken":identity})),
        GAME_ERROR,
    )?;
    let mc = required(&token, "access_token")?;
    let expires = token["expires_in"]
        .as_i64()
        .filter(|t| *t > 0)
        .context("Minecraft returned an expired session. Sign in again.")?;
    let expires_at = Utc::now().timestamp() + expires.min(86400);
    let (uuid, name, skin) = java_identity(transport, job, mc)?;
    Ok(Account {
        skin,
        login: Login {
            name,
            uuid,
            access_token: mc.into(),
            xuid: user["xid"].as_str().unwrap_or_default().into(),
        },
        refresh_token: refresh.into(),
        client_id: client_id.into(),
        expires_at,
    })
}

pub fn sign_in(job: &Job, open: impl FnOnce(String)) -> Result<Account> {
    sign_in_with(&client()?, job, open)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn test_account() -> Account {
    Account {
        skin: None,
        login: Login {
            name: "TestPlayer".into(),
            uuid: Uuid::new_v4(),
            access_token: "test-game".into(),
            xuid: String::new(),
        },
        client_id: CLIENT_ID.into(),
        refresh_token: "test-refresh".into(),
        expires_at: Utc::now().timestamp() + 3600,
    }
}
