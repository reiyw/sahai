//! Signing in to a T3 server, as T3 expects an outside MCP client to: OAuth 2.1 with PKCE, a client registered on
//! the spot, and a redirect to a loopback address that Sahai listens on (RFC 8252). T3 accepts only https or
//! loopback redirects, and issues no refresh token: the token lasts until it expires (30 days), then Sahai asks to
//! sign in again. The reference: https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/apps/server/src/auth/McpOAuth.ts

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

/// What a sign-in gives: the server's address and a token for its MCP endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Credentials {
    pub server: String,
    pub token: String,
    /// Seconds since the Unix epoch.
    pub expires_at: u64,
}

impl Credentials {
    pub fn expired(&self) -> bool {
        now() >= self.expires_at
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `input` as the base address of a server: http(s), no path, no trailing slash.
pub fn server_address(input: &str) -> Result<String, String> {
    let input = input.trim();
    let with_scheme = if input.contains("://") { input.to_owned() } else { format!("https://{input}") };
    let url = Url::parse(&with_scheme).map_err(|_| format!("{input} はサーバーのアドレスとして読めません"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!("{input} はサーバーのアドレスとして読めません"));
    }
    Ok(url.origin().ascii_serialization())
}

fn random(bytes: usize) -> String {
    let mut buffer = vec![0; bytes];
    getrandom::fill(&mut buffer).expect("the system's random source");
    URL_SAFE_NO_PAD.encode(buffer)
}

fn read_json(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    what: &str,
) -> Result<(u16, Value), String> {
    let mut response = response.map_err(|e| format!("{what}: T3 に接続できません: {e}"))?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().map_err(|e| format!("{what}: 応答を読めません: {e}"))?;
    let value = serde_json::from_str(&body).unwrap_or(Value::Null);
    Ok((status, value))
}

fn oauth_error(what: &str, status: u16, value: &Value) -> String {
    let detail = value["error_description"].as_str().or(value["error"].as_str()).unwrap_or("");
    format!("{what}: HTTP {status} {detail}").trim_end().to_owned()
}

/// A sign-in waiting for the person: open `url` in a browser, then call `finish`.
pub struct SignIn {
    pub url: String,
    server: String,
    token_endpoint: String,
    client_id: String,
    redirect_uri: String,
    verifier: String,
    state: String,
    listener: TcpListener,
    agent: ureq::Agent,
}

impl SignIn {
    /// Reads the server's OAuth endpoints, listens on a free loopback port and registers Sahai there.
    pub fn start(server: &str) -> Result<Self, String> {
        let server = server_address(server)?;
        let agent = crate::t3::agent(Duration::from_secs(30));
        let what = "サインインの準備";
        let (status, metadata) =
            read_json(agent.get(format!("{server}/.well-known/oauth-authorization-server")).call(), what)?;
        let endpoint = |name: &str| {
            metadata[name].as_str().map(str::to_owned).ok_or_else(|| {
                format!("{server} は T3 のサーバーではないか、サインインに対応していません (HTTP {status})")
            })
        };
        let (authorize, token_endpoint, register) =
            (endpoint("authorization_endpoint")?, endpoint("token_endpoint")?, endpoint("registration_endpoint")?);

        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("{what}: ポートを開けません: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let registration = serde_json::json!({
            "client_name": "Sahai",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let (status, client) = read_json(
            agent.post(&register).header("content-type", "application/json").send(registration.to_string()),
            what,
        )?;
        let client_id = match client["client_id"].as_str() {
            Some(id) if (200..300).contains(&status) => id.to_owned(),
            _ => return Err(oauth_error("Sahai を T3 に登録できません", status, &client)),
        };

        let verifier = random(32);
        let state = random(16);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = Url::parse(&authorize).map_err(|e| format!("{what}: {authorize}: {e}"))?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state);
        Ok(Self { url: url.into(), server, token_endpoint, client_id, redirect_uri, verifier, state, listener, agent })
    }

    /// Waits up to `timeout` for the browser to come back with a code, and trades the code for a token.
    pub fn finish(self, timeout: Duration) -> Result<Credentials, String> {
        let code = self.wait_for_code(timeout)?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("client_id", self.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        let what = "サインインの仕上げ";
        let (status, token) = read_json(self.agent.post(&self.token_endpoint).send_form(form), what)?;
        let Some(access_token) = token["access_token"].as_str().filter(|_| (200..300).contains(&status)) else {
            return Err(oauth_error("T3 がトークンを発行しませんでした", status, &token));
        };
        // Without expires_in, an hour: Sahai asks again rather than trusting a token past its time.
        let lifetime = token["expires_in"].as_u64().unwrap_or(3600);
        Ok(Credentials { server: self.server, token: access_token.to_owned(), expires_at: now() + lifetime })
    }

    fn wait_for_code(&self, timeout: Duration) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        self.listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(result) = self.answer(stream) {
                        return result;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("ブラウザーでの承認を待つ時間が過ぎました。もう一度サインインしてください。".into());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(format!("ブラウザーからの応答を受け取れません: {e}")),
            }
        }
    }

    /// Answers one connection to the loopback port. None: not the redirect (a favicon, a stray request), keep
    /// waiting.
    fn answer(&self, mut stream: TcpStream) -> Option<Result<String, String>> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).ok()?;
        let target = line.split_whitespace().nth(1)?;
        let url = Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
        let reply = |stream: &mut TcpStream, status: &str, text: &str| {
            let body = format!(
                "<!doctype html><meta charset=utf-8><title>Sahai</title>\
                 <p style=\"font: 16px sans-serif; margin: 3em\">{text}</p>"
            );
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
        };
        if url.path() != "/callback" {
            reply(&mut stream, "404 Not Found", "");
            return None;
        }
        let query = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
        if query("state").as_deref() != Some(self.state.as_str()) {
            // Not this sign-in's redirect: an older tab, or another page guessing the port.
            reply(&mut stream, "400 Bad Request", "このサインインの応答ではありません。Sahai からやり直してください。");
            return None;
        }
        if let Some(code) = query("code") {
            reply(&mut stream, "200 OK", "サインインしました。このタブを閉じて Sahai に戻ってください。");
            return Some(Ok(code));
        }
        let reason = query("error_description").or_else(|| query("error")).unwrap_or_default();
        reply(&mut stream, "200 OK", "サインインできませんでした。Sahai に戻ってください。");
        Some(Err(format!("サインインできませんでした: {reason}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::t3::fake::{Response, serve};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn server_addresses() {
        assert_eq!(server_address("http://127.0.0.1:3773/").unwrap(), "http://127.0.0.1:3773");
        assert_eq!(server_address(" dev.tail1.ts.net ").unwrap(), "https://dev.tail1.ts.net");
        assert_eq!(server_address("https://dev.tail1.ts.net/mcp").unwrap(), "https://dev.tail1.ts.net");
        assert!(server_address("ftp://host").is_err());
        assert!(server_address("").is_err());
    }

    /// A server that issues `token` for the code `c1` to the verifier that matches the authorization's challenge.
    fn oauth_server() -> String {
        let challenge = Arc::new(Mutex::new(String::new()));
        let (address, _) = serve(move |request| {
            let path = request.target.split('?').next().unwrap();
            match (request.method.as_str(), path) {
                ("GET", "/.well-known/oauth-authorization-server") => {
                    let base = format!("http://{}", request.headers["host"]);
                    Response::json(json!({
                        "authorization_endpoint": format!("{base}/oauth/mcp/authorize"),
                        "token_endpoint": format!("{base}/oauth/mcp/token"),
                        "registration_endpoint": format!("{base}/oauth/mcp/register"),
                    }))
                }
                ("POST", "/oauth/mcp/register") => {
                    let body: Value = serde_json::from_str(&request.body).unwrap();
                    assert_eq!(body["token_endpoint_auth_method"], "none");
                    Response::json(json!({"client_id": "client-1"}))
                }
                ("POST", "/oauth/mcp/token") => {
                    let form: Vec<(String, String)> =
                        url::form_urlencoded::parse(request.body.as_bytes()).into_owned().collect();
                    let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
                    let hashed = URL_SAFE_NO_PAD.encode(Sha256::digest(get("code_verifier").as_bytes()));
                    if get("code") != "c1" || hashed != *challenge.lock().unwrap() {
                        return Response { status: 400, ..Response::json(json!({"error": "invalid_grant"})) };
                    }
                    assert_eq!(get("client_id"), "client-1");
                    Response::json(json!({"access_token": "token", "token_type": "Bearer", "expires_in": 600}))
                }
                ("POST", "/challenge") => {
                    *challenge.lock().unwrap() = request.body.clone();
                    Response::status(204)
                }
                _ => Response::status(404),
            }
        });
        address
    }

    /// What the browser does after the person approves: follow the redirect with `code`.
    fn approve(sign_in: &SignIn, server: &str, code: &str, state: Option<&str>) {
        let url = Url::parse(&sign_in.url).unwrap();
        let query = |name: &str| url.query_pairs().find(|(k, _)| k == name).unwrap().1.into_owned();
        let agent = crate::t3::agent(Duration::from_secs(5));
        agent.post(format!("{server}/challenge")).send(query("code_challenge")).unwrap();
        let mut redirect = Url::parse(&query("redirect_uri")).unwrap();
        redirect.query_pairs_mut().append_pair("code", code).append_pair("state", state.unwrap_or(&query("state")));
        std::thread::spawn(move || agent.get(redirect.as_str()).call().map(drop));
    }

    #[test]
    fn signs_in() {
        let server = oauth_server();
        let sign_in = SignIn::start(&server).unwrap();
        assert!(sign_in.url.starts_with(&format!("{server}/oauth/mcp/authorize?")));
        assert!(sign_in.url.contains("code_challenge_method=S256"));
        approve(&sign_in, &server, "c1", None);
        let credentials = sign_in.finish(Duration::from_secs(10)).unwrap();
        assert_eq!((credentials.server.as_str(), credentials.token.as_str()), (server.as_str(), "token"));
        assert!(!credentials.expired());
        assert!(credentials.expires_at <= now() + 600);
    }

    #[test]
    fn a_redirect_from_another_sign_in_is_ignored() {
        let server = oauth_server();
        let sign_in = SignIn::start(&server).unwrap();
        approve(&sign_in, &server, "c1", Some("someone-else"));
        let err = sign_in.finish(Duration::from_millis(1500)).unwrap_err();
        assert!(err.contains("時間が過ぎました"), "{err}");
    }

    #[test]
    fn a_refused_code_is_reported() {
        let server = oauth_server();
        let sign_in = SignIn::start(&server).unwrap();
        approve(&sign_in, &server, "wrong", None);
        let err = sign_in.finish(Duration::from_secs(10)).unwrap_err();
        assert!(err.contains("invalid_grant"), "{err}");
    }

    #[test]
    fn not_a_t3_server() {
        let (address, _) = serve(|_| Response::status(404));
        let err = SignIn::start(&address).map(drop).unwrap_err();
        assert!(err.contains("T3 のサーバーではない"), "{err}");
    }
}
