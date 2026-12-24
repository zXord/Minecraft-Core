//! A 403 from the Minecraft token exchange can also be an upstream web page.
//! Only fixed classifications leave this module, never the provider's text.
use super::Job;
use std::io::Read;

const LIMIT: u64 = 16 * 1024;

pub(super) fn minecraft_sign_in(response: impl Read, job: &Job) -> anyhow::Error {
    let mut bytes = Vec::new();
    let read = response.take(LIMIT + 1).read_to_end(&mut bytes);
    if let Err(cancelled) = job.check() {
        return cancelled;
    }
    let reason = if read.is_ok() && bytes.len() <= LIMIT as usize {
        classify(&bytes)
    } else {
        Denial::Unknown
    };
    #[cfg(feature = "desktop")]
    job.annotate(serde_json::json!({"minecraftReason": reason.label()}));
    anyhow::anyhow!(reason.message())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Denial {
    Registration,
    BlockPage,
    WebPage,
    OtherJson,
    Unknown,
}

impl Denial {
    #[cfg(feature = "desktop")]
    fn label(self) -> &'static str {
        match self {
            Self::Registration => "invalid_app_registration",
            Self::BlockPage => "request_blocked",
            Self::WebPage => "html_response",
            Self::OtherJson => "other_json",
            Self::Unknown => "unknown",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Registration => {
                "Microsoft sign-in worked. Minecraft reported “Invalid app registration” for Core Launcher."
            }
            Self::BlockPage => {
                "The Minecraft sign-in request was blocked. Try again later or on another network."
            }
            Self::WebPage => {
                "Minecraft sign-in returned an unexpected web page. Check your connection and try again."
            }
            Self::OtherJson | Self::Unknown => {
                "Minecraft denied sign-in (403). Open the log for details."
            }
        }
    }
}

fn classify(body: &[u8]) -> Denial {
    let Ok(text) = std::str::from_utf8(body) else {
        return Denial::Unknown;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(text) {
        for key in ["errorMessage", "error", "message"] {
            if let Some(message) = fields.get(key).and_then(|v| v.as_str()) {
                let first = message
                    .split([',', '.', ':', '\n'])
                    .next()
                    .unwrap_or_default()
                    .trim();
                if first.eq_ignore_ascii_case("Invalid app registration")
                    || first.eq_ignore_ascii_case("invalid_app_registration")
                {
                    return Denial::Registration;
                }
            }
        }
        return Denial::OtherJson;
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        if lower.contains("the request is blocked") {
            return Denial::BlockPage;
        }
        return Denial::WebPage;
    }
    Denial::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_registration_from_an_html_block_and_an_unexplained_refusal() {
        for (body, expected) in [
            (
                r#"{"path":"/authentication/login_with_xbox","errorMessage":"Invalid app registration, see https://aka.ms/AppRegInfo for more information"}"#,
                Denial::Registration,
            ),
            (
                r#"{"error":"INVALID_APP_REGISTRATION"}"#,
                Denial::Registration,
            ),
            (
                r#"{"error":"FORBIDDEN","message":"Test Invalid app registration"}"#,
                Denial::OtherJson,
            ),
            (
                r#"{"error":"FORBIDDEN","data":{"message":"Invalid app registration"}}"#,
                Denial::OtherJson,
            ),
            (
                r#"{"errorMessage":"Invalid app registration status could not be determined"}"#,
                Denial::OtherJson,
            ),
            (
                r#"{"message":"<html>The request is blocked.</html>"}"#,
                Denial::OtherJson,
            ),
            (
                "\u{feff}   <!DOCTYPE HTML><html>The request is blocked.</html>",
                Denial::BlockPage,
            ),
            (
                "<HTML lang='en'><title>Other HTML</title></HTML>",
                Denial::WebPage,
            ),
            ("Invalid app registration", Denial::Unknown),
            (
                r#"{"errorMessage":"Invalid app registration""#,
                Denial::Unknown,
            ),
            ("", Denial::Unknown),
        ] {
            assert_eq!(classify(body.as_bytes()), expected);
        }
        assert_eq!(classify(&[0xff]), Denial::Unknown);
    }

    #[test]
    fn oversized_or_cancelled_responses_cannot_be_mistaken_for_an_app_decision() {
        let mut input = std::io::Cursor::new(format!(
            r#"{{"errorMessage":"Invalid app registration"}}{}"#,
            " ".repeat(64 * 1024)
        ));
        let job = Job::observed();
        let err = minecraft_sign_in(&mut input, &job);
        assert_eq!(input.position(), LIMIT + 1);
        assert_eq!(err.to_string(), Denial::Unknown.message());
        let job = Job::observed();
        job.cancel();
        let err = minecraft_sign_in(&br#"{"error":"invalid_app_registration"}"#[..], &job);
        assert_eq!(err.to_string(), "Operation cancelled");
        #[cfg(feature = "desktop")]
        assert!(job.facts().is_empty());
    }
}
