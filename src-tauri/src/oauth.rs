//! "Sign in with Microsoft" for Outlook. Microsoft turned off app passwords, so Outlook needs this.
//!
//! The standard desktop-app flow (OAuth 2 + PKCE): open Microsoft's sign-in page in your browser,
//! catch the answer on a one-time local address, swap it for tokens. Your Microsoft password never
//! touches Inlet. We keep a "refresh token" in the Keychain and trade it for a fresh access token
//! (valid ~1 hour) when needed.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const AUTHORIZE: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const TOKEN: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
const SCOPES: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access";

/// What we keep in the Keychain for an Outlook account.
#[derive(Serialize, Deserialize, Clone)]
pub struct Secret {
    pub client_id: String,
    pub refresh_token: String,
}

pub struct Tokens {
    pub secret: Secret,
    pub access_token: String,
    pub expires: Instant,
}

fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("system random numbers");
    URL_SAFE_NO_PAD.encode(b)
}

/// Opens Microsoft's sign-in page and waits (up to 5 minutes) for you to finish.
pub fn sign_in(client_id: &str, email: &str, open: impl Fn(&str)) -> Result<Tokens, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let redirect = format!("http://localhost:{}", listener.local_addr().map_err(|e| e.to_string())?.port());
    let verifier = random(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random(16);
    let url = url::Url::parse_with_params(
        AUTHORIZE,
        &[
            ("client_id", client_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", SCOPES),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("login_hint", email),
            ("prompt", "select_account"),
        ],
    )
    .map_err(|e| e.to_string())?;
    open(url.as_str());

    let params = wait_for_answer(&listener, Duration::from_secs(300))?;
    let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    if let Some(e) = get("error") {
        return Err(match e.as_str() {
            "access_denied" => "Sign-in was cancelled.".into(),
            _ => format!("Microsoft said no: {}", get("error_description").unwrap_or(e)),
        });
    }
    if get("state").as_deref() != Some(state.as_str()) {
        return Err("The sign-in answer didn't match. Please try again.".into());
    }
    let code = get("code").ok_or("Microsoft didn't send a sign-in code. Please try again.")?;
    token_call(
        client_id,
        &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("code_verifier", &verifier)],
    )
}

/// Trade the saved refresh token for a fresh access token.
pub fn refresh(secret: &Secret) -> Result<Tokens, String> {
    token_call(&secret.client_id, &[("grant_type", "refresh_token"), ("refresh_token", &secret.refresh_token)])
        .map_err(|e| format!("Outlook sign-in expired. Remove the account and sign in again. ({e})"))
}

/// The browser comes back to http://localhost:PORT/?code=…  Answer it with a small "you can close this" page.
fn wait_for_answer(listener: &TcpListener, wait: Duration) -> Result<Vec<(String, String)>, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).ok();
                stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).ok();
                // "GET /?code=…&state=… HTTP/1.1"
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                let params: Vec<(String, String)> = url::Url::parse(&format!("http://localhost{path}"))
                    .map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
                    .unwrap_or_default();
                if !params.iter().any(|(k, _)| k == "code" || k == "error") {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue; // e.g. the browser asking for a favicon
                }
                let page = "<!doctype html><meta charset=utf-8><title>Inlet</title>\
                    <body style=\"font:16px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:90vh;color:#1d1d1f\">\
                    <div style=\"text-align:center\"><h2>Done ✓</h2><p>You can close this tab and go back to Inlet.</p></div>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
                return Ok(params);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if start.elapsed() > wait {
                    return Err("Sign-in took too long. Please try again.".into());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn token_call(client_id: &str, form: &[(&str, &str)]) -> Result<Tokens, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).timeout(Duration::from_secs(30)).build();
    let mut all = vec![("client_id", client_id), ("scope", SCOPES)];
    all.extend_from_slice(form);
    let body = match agent.post(TOKEN).send_form(&all) {
        Ok(r) => r.into_string().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(_, r)) => {
            let v: serde_json::Value = serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or_default();
            let msg = v["error_description"].as_str().unwrap_or("unknown error");
            return Err(msg.lines().next().unwrap_or(msg).to_string());
        }
        Err(e) => return Err(format!("Can't reach Microsoft. Are you online? ({e})")),
    };
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let access_token = v["access_token"].as_str().ok_or("Microsoft sent no access token.")?.to_string();
    let refresh_token = v["refresh_token"].as_str().ok_or("Microsoft sent no refresh token.")?.to_string();
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    Ok(Tokens {
        secret: Secret { client_id: client_id.to_string(), refresh_token },
        access_token,
        // Renew 5 minutes early so a sync never starts with a token about to die.
        expires: Instant::now() + Duration::from_secs(secs.saturating_sub(300)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn catches_the_browser_answer_and_ignores_favicon() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut a = TcpStream::connect(("127.0.0.1", port)).unwrap();
            a.write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n").unwrap();
            let mut b = TcpStream::connect(("127.0.0.1", port)).unwrap();
            b.write_all(b"GET /?code=abc%2B1&state=xyz HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut reply = String::new();
            std::io::Read::read_to_string(&mut b, &mut reply).ok();
            reply
        });
        let p = wait_for_answer(&listener, Duration::from_secs(5)).unwrap();
        assert!(p.contains(&("code".into(), "abc+1".into())) && p.contains(&("state".into(), "xyz".into())));
        assert!(t.join().unwrap().contains("go back to Inlet"));
    }

    #[test]
    fn pkce_challenge_matches_the_standard_example() {
        // RFC 7636 appendix B.
        let c = URL_SAFE_NO_PAD.encode(Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));
        assert_eq!(c, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_ne!(random(16), random(16));
    }
}
