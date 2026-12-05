//! T3's MCP endpoint (`<server>/mcp`) over Streamable HTTP, with the token of an OAuth sign-in (auth.rs).
//!
//! What the T3 CLI's own client does, in Rust: one session opened with `initialize`, `tools/call` for each call,
//! and a reply that is either JSON or a stream of server-sent events. The reference:
//! https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/apps/server/src/mcp/AcpMcpStdioBridge.ts (`mcpToolSession`)

use serde_json::{Value, json};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// The message of an error that only signing in again resolves: the token expired or was revoked.
pub const SIGNED_OUT: &str = "T3 のサインインが切れています。サインインし直してください。";

/// Calls one of T3's MCP tools and returns its `structuredContent`.
pub trait T3: Sync {
    fn call(&self, tool: &str, args: Value) -> Result<Value, String>;
}

/// Tests stand in for the server with a closure.
impl<F> T3 for F
where
    F: Fn(&str, Value) -> Result<Value, String> + Sync,
{
    fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        self(tool, args)
    }
}

const PROTOCOL_VERSION: &str = "2025-06-18";

/// An agent for one request at a time to T3, `timeout` for each.
pub(crate) fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into()
}

#[derive(Clone, Default)]
struct Session {
    id: Option<String>,
    protocol: Option<String>,
}

enum Failure {
    /// The server no longer knows the session (HTTP 404): open a new one.
    SessionGone,
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::Other(message)
    }
}

/// A T3 server's MCP endpoint. One session, opened on the first call and shared by every thread.
pub struct Mcp {
    server: String,
    endpoint: String,
    authorization: String,
    agent: ureq::Agent,
    session: Mutex<Option<Session>>,
    next_id: AtomicU64,
}

impl Mcp {
    /// `server` is the address signed in to, such as `http://127.0.0.1:3773`; 30 seconds for each request.
    pub fn new(server: &str, token: &str) -> Self {
        let server = server.trim_end_matches('/').to_owned();
        Self {
            endpoint: format!("{server}/mcp"),
            server,
            authorization: format!("Bearer {token}"),
            agent: agent(Duration::from_secs(30)),
            session: Mutex::new(None),
            next_id: AtomicU64::new(0),
        }
    }

    /// POSTs one JSON-RPC message and returns the messages of the reply.
    fn post(&self, session: &Session, message: &Value) -> Result<(Session, Vec<Value>), Failure> {
        let mut request = self
            .agent
            .post(&self.endpoint)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("authorization", &self.authorization);
        if let Some(id) = &session.id {
            request = request.header("mcp-session-id", id);
        }
        if let Some(version) = &session.protocol {
            request = request.header("mcp-protocol-version", version);
        }
        let mut response =
            request.send(message.to_string()).map_err(|e| format!("T3 ({}) に接続できません: {e}", self.server))?;
        let mut session = session.clone();
        if let Some(id) = response.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            session.id = Some(id.to_owned());
        }
        let status = response.status().as_u16();
        match status {
            401 | 403 => return Err(Failure::Other(SIGNED_OUT.into())),
            404 if session.id.is_some() => return Err(Failure::SessionGone),
            202 | 204 => return Ok((session, vec![])),
            200..=299 => {}
            _ => return Err(Failure::Other(format!("T3 の MCP が HTTP {status} を返しました"))),
        }
        let streamed = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream"));
        let body = response.body_mut().read_to_string().map_err(|e| format!("T3 の応答を読めません: {e}"))?;
        let messages = if streamed { event_data(&body) } else { vec![body] };
        let mut replies = vec![];
        for text in messages.iter().filter(|t| !t.trim().is_empty()) {
            match serde_json::from_str(text).map_err(|e| format!("T3 の応答を読めません: {e}"))? {
                Value::Array(batch) => replies.extend(batch),
                one => replies.push(one),
            }
        }
        let mut answers = vec![];
        for reply in replies {
            if let Some(version) = reply["result"]["protocolVersion"].as_str() {
                session.protocol = Some(version.to_owned());
            }
            // A request from the server inside the stream: answered, so that it does not wait on Sahai.
            if let (Some(id), Some(method)) = (reply.get("id"), reply["method"].as_str()) {
                let answer = if method == "ping" {
                    json!({"jsonrpc": "2.0", "id": id, "result": {}})
                } else {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
                };
                self.post(&session, &answer)?;
                continue;
            }
            answers.push(reply);
        }
        Ok((session, answers))
    }

    /// The `result` of a JSON-RPC request.
    fn request(&self, session: &Session, method: &str, params: Value) -> Result<(Session, Value), Failure> {
        let id = format!("sahai-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let (session, replies) = self.post(session, &message)?;
        let reply = replies.into_iter().find(|r| r["id"] == id.as_str());
        match reply {
            Some(mut reply) if reply.get("error").is_none() => Ok((session, reply["result"].take())),
            Some(reply) => {
                let message = reply["error"]["message"].as_str().unwrap_or("").replace('\n', " ");
                Err(Failure::Other(format!("T3 が {method} を拒否しました: {message}")))
            }
            None => Err(Failure::Other(format!("T3 が {method} に答えませんでした"))),
        }
    }

    fn open_session(&self) -> Result<Session, Failure> {
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "sahai", "version": env!("CARGO_PKG_VERSION")},
        });
        let (session, _) = self.request(&Session::default(), "initialize", params)?;
        let (session, _) = self.post(&session, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(session)
    }

    fn session(&self) -> Result<Session, Failure> {
        let mut current = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_none() {
            *current = Some(self.open_session()?);
        }
        Ok(current.clone().expect("opened"))
    }

    fn call_once(&self, tool: &str, args: &Value) -> Result<Value, Failure> {
        let session = self.session()?;
        let (_, result) = self.request(&session, "tools/call", json!({"name": tool, "arguments": args}))?;
        Ok(result)
    }
}

impl T3 for Mcp {
    fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        let result = match self.call_once(tool, &args) {
            // The server dropped the session (it restarted, or the session aged out) before acting on the call,
            // so calling again in a new one cannot do anything twice.
            Err(Failure::SessionGone) => {
                *self.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.call_once(tool, &args)
            }
            other => other,
        };
        let mut result = result.map_err(|failure| match failure {
            Failure::SessionGone => "T3 が MCP のセッションを受け付けません".to_owned(),
            Failure::Other(message) => message,
        })?;
        if result["isError"] == true {
            let text = result["content"][0]["text"].as_str().unwrap_or("").to_owned();
            // T3 words its failures as JSON with a `message`.
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or(text);
            return Err(if message.is_empty() { format!("{tool} が失敗しました") } else { message });
        }
        match result["structuredContent"].take() {
            Value::Null => Err(format!("T3 の {tool} の応答に structuredContent がありません")),
            content => Ok(content),
        }
    }
}

/// The `data` of each event in a server-sent event stream.
fn event_data(body: &str) -> Vec<String> {
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    body.split("\n\n")
        .map(|event| {
            event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|data| data.strip_prefix(' ').unwrap_or(data))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|data| !data.is_empty())
        .collect()
}

#[cfg(test)]
pub(crate) mod fake {
    //! A one-thread HTTP server for tests: each connection gets one request and the handler's answer.

    use std::{
        collections::HashMap,
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    #[derive(Debug, Clone)]
    pub struct Request {
        pub method: String,
        pub target: String,
        pub headers: HashMap<String, String>,
        pub body: String,
    }

    pub struct Response {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Response {
        pub fn json(body: serde_json::Value) -> Self {
            Self {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body: body.to_string(),
            }
        }
        pub fn status(status: u16) -> Self {
            Self { status, headers: vec![], body: String::new() }
        }
        pub fn with(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.into(), value.into()));
            self
        }
    }

    /// Serves until the test ends; returns the base address and every request received.
    pub fn serve(handler: impl Fn(&Request) -> Response + Send + 'static) -> (String, Arc<Mutex<Vec<Request>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, target) = (parts.next().unwrap().to_owned(), parts.next().unwrap().to_owned());
                let mut headers = HashMap::new();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let header = header.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    let (name, value) = header.split_once(':').unwrap();
                    headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
                }
                let length = headers.get("content-length").map_or(0, |v| v.parse().unwrap());
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request = Request { method, target, headers, body: String::from_utf8(body).unwrap() };
                let response = handler(&request);
                log.lock().unwrap().push(request);
                let mut head = format!(
                    "HTTP/1.1 {} X\r\nconnection: close\r\ncontent-length: {}\r\n",
                    response.status,
                    response.body.len()
                );
                for (name, value) in response.headers {
                    head += &format!("{name}: {value}\r\n");
                }
                let _ = stream.write_all(format!("{head}\r\n{}", response.body).as_bytes());
            }
        });
        (address, seen)
    }
}

#[cfg(test)]
mod tests {
    use super::{fake::*, *};

    /// A server that opens session `s1` and answers `tools/call` with `answer`.
    fn server(answer: impl Fn(&Value) -> Response + Send + 'static) -> (Mcp, std::sync::Arc<Mutex<Vec<Request>>>) {
        let (address, seen) = serve(move |request| {
            let message: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
            match message["method"].as_str() {
                Some("initialize") => Response::json(json!({
                    "jsonrpc": "2.0", "id": message["id"], "result": {"protocolVersion": "2025-03-26"}
                }))
                .with("mcp-session-id", "s1"),
                Some("notifications/initialized") => Response::status(202),
                _ => answer(&message),
            }
        });
        (Mcp::new(&address, "secret"), seen)
    }

    fn result(message: &Value, result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": message["id"], "result": result})
    }

    #[test]
    fn calls_a_tool_in_one_session() {
        let (mcp, seen) =
            server(|m| Response::json(result(m, json!({"structuredContent": {"echo": m["params"]["arguments"]}}))));
        assert_eq!(mcp.call("t3_project_list", json!({"limit": 1})).unwrap(), json!({"echo": {"limit": 1}}));
        assert_eq!(mcp.call("t3_project_list", json!({"limit": 2})).unwrap(), json!({"echo": {"limit": 2}}));
        let seen = seen.lock().unwrap();
        // One initialize for both calls.
        assert_eq!(seen.len(), 4);
        assert!(seen.iter().all(|r| r.headers["authorization"] == "Bearer secret" && r.target == "/mcp"));
        assert!(seen[1..].iter().all(|r| r.headers["mcp-session-id"] == "s1"));
        assert_eq!(seen[3].headers["mcp-protocol-version"], "2025-03-26");
        let call: Value = serde_json::from_str(&seen[3].body).unwrap();
        assert_eq!(call["params"], json!({"name": "t3_project_list", "arguments": {"limit": 2}}));
    }

    #[test]
    fn reads_a_streamed_reply() {
        let (mcp, _) = server(|m| {
            let ping = json!({"jsonrpc": "2.0", "id": "p", "method": "ping"});
            let notice = json!({"jsonrpc": "2.0", "method": "notifications/progress"});
            let done = result(m, json!({"structuredContent": {"ok": "日本語"}}));
            if m["id"] == "p" {
                return Response::status(202);
            }
            let body = format!("event: message\r\ndata: {ping}\r\n\r\ndata: {notice}\n\nid: 3\ndata: {done}\n\n");
            Response { status: 200, headers: vec![("content-type".into(), "text/event-stream".into())], body }
        });
        assert_eq!(mcp.call("t3_thread_list", json!({})).unwrap(), json!({"ok": "日本語"}));
    }

    #[test]
    fn a_tool_error_is_its_message() {
        let failure = json!({"_tag": "OrchestratorMcpFailure", "message": "Thread not found."}).to_string();
        let (mcp, _) = server(move |m| {
            Response::json(result(m, json!({"isError": true, "content": [{"type": "text", "text": failure}]})))
        });
        assert_eq!(mcp.call("t3_thread_read", json!({})).unwrap_err(), "Thread not found.");
    }

    #[test]
    fn an_expired_token_asks_to_sign_in() {
        let (address, _) = serve(|_| Response::status(401));
        assert_eq!(Mcp::new(&address, "old").call("t3_project_list", json!({})).unwrap_err(), SIGNED_OUT);
    }

    #[test]
    fn a_lost_session_is_opened_again() {
        let calls = AtomicU64::new(0);
        let (mcp, seen) = server(move |m| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Response::status(404)
            } else {
                Response::json(result(m, json!({"structuredContent": {}})))
            }
        });
        mcp.call("t3_project_list", json!({})).unwrap();
        let methods: Vec<_> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str::<Value>(&r.body).unwrap()["method"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(methods, ["initialize", "notifications/initialized", "tools/call"].repeat(2));
    }

    #[test]
    fn an_unreachable_server_is_reported() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let err = Mcp::new(&address, "t").call("t3_project_list", json!({})).unwrap_err();
        assert!(err.contains("接続できません"), "{err}");
    }
}
