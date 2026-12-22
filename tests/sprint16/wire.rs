//! A wire-level, local-only model fixture. It never uses the installed app or motor.
use crate::{
    Event, Result,
    chat::Chat,
    engine::{EngineKind, EngineProfile},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 512 * 1024;
const MAX_HEADERS: usize = 16 * 1024;
pub const SITE_REQUEST: &str = "crie um site de vendas em html completo";
pub const PRIVATE_REASONING: &str = "s16-private-reasoning-only";

pub struct Fixture {
    pub install: PathBuf,
    pub project: PathBuf,
    root: PathBuf,
    pub preserve: bool,
}
impl Fixture {
    pub fn new(label: &str) -> Result<Self> {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        assert!(
            label
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        );
        let root = std::env::temp_dir().canonicalize()?.join(format!(
            "Bobo-S16-fixture-{}-{}-{}-{label}",
            std::process::id(),
            crate::stamp(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let fixture = Self {
            install: root.join("install"),
            project: root.join("project"),
            root,
            preserve: false,
        };
        fs::create_dir(&fixture.install)?;
        fs::create_dir(&fixture.project)?;
        Ok(fixture)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if !self.preserve
            && self
                .root
                .canonicalize()
                .is_ok_and(|actual| actual == self.root)
            && self
                .root
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("Bobo-S16-fixture-"))
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

pub fn chat(fixture: &Fixture, endpoint: &str) -> Result<(Chat, mpsc::Receiver<Event>)> {
    chat_for(&fixture.project, endpoint, "s16-mock")
}

pub fn chat_for(
    project: &Path,
    endpoint: &str,
    model: &str,
) -> Result<(Chat, mpsc::Receiver<Event>)> {
    let (tx, events) = mpsc::channel();
    let mut chat = Chat {
        session: Default::default(),
        connection: Default::default(),
        detached: false,
        tx,
        cancel: Default::default(),
        folder: project.to_path_buf(),
    };
    chat.session.engine = EngineProfile::new(
        EngineKind::Custom,
        Some(endpoint),
        Some(model),
        Some(32_768),
    )?;
    assert!(
        !chat.session.enabled(),
        "fixture must exercise the default-off approval policy"
    );
    Ok((chat, events))
}

pub fn project_entries(path: &Path) -> Result<Vec<String>> {
    let mut files = fs::read_dir(path)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    Ok(files)
}

pub fn text(reason: &str, content: &str, tokens: u64) -> Value {
    json!({
        "choices": [{"index":0, "finish_reason":reason, "message":{
            "role":"assistant", "content":content, "reasoning_content":PRIVATE_REASONING
        }}],
        "usage":{"prompt_tokens":140,"completion_tokens":tokens,"total_tokens":140+tokens}
    })
}
pub fn call(id: &str, name: &str, args: Value) -> Value {
    raw_call(id, name, &args.to_string())
}
pub fn raw_call(id: &str, name: &str, args: &str) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args}})
}
pub fn calls(reason: &str, tool_calls: Vec<Value>) -> Value {
    let mut reply = text(reason, "", if reason == "length" { 3_072 } else { 67 });
    reply["choices"][0]["message"]["content"] = Value::Null;
    reply["choices"][0]["message"]["tool_calls"] = json!(tool_calls);
    reply
}
pub fn has_tool(req: &Value, name: &str) -> bool {
    req["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == name))
}

pub type Step = Box<dyn FnOnce(&Value) -> Result<Value> + Send>;
pub fn step(f: impl FnOnce(&Value) -> Result<Value> + Send + 'static) -> Step {
    Box::new(f)
}
pub fn reply(value: Value) -> Step {
    step(move |_| Ok(value))
}

pub struct Mock {
    endpoint: String,
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<Result<Vec<Value>>>>,
}
impl Mock {
    pub fn start(script: Vec<Step>) -> Result<Self> {
        Self::start_for_alias("s16-mock", script)
    }

    pub fn start_for_alias(model_alias: &str, script: Vec<Step>) -> Result<Self> {
        let model_alias = model_alias.to_owned();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let server = thread::Builder::new().name("s16-wire-mock".into()).spawn(move || {
            let mut observed = Vec::new();
            for action in script {
                let until = Instant::now() + DEADLINE;
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            assert!(peer.ip().is_loopback(), "mock accepts only loopback");
                            break stream;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if cancel.load(Ordering::Acquire) || Instant::now() >= until {
                                return Err(format!("expected completion request {}", observed.len()+1).into());
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(DEADLINE))?;
                stream.set_write_timeout(Some(DEADLINE))?;
                let request = request(&mut stream)?;
                assert_eq!(request["model"], model_alias.as_str());
                assert_eq!(request["stream"], false);
                assert!(
                    !request.to_string().contains(PRIVATE_REASONING),
                    "hidden reasoning echoed into the model wire"
                );
                let response = action(&request)?;
                let body = serde_json::to_vec(&response)?;
                write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len())?;
                stream.write_all(&body)?;
                stream.flush()?;
                observed.push(request);
            }
            // Keep the listener live until the caller returns. An extra model request is
            // observable even in cases where the application swallows the HTTP failure.
            loop {
                match listener.accept() {
                    Ok(_) => return Err("unexpected extra completion request".into()),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if cancel.load(Ordering::Acquire) { break; }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(observed)
        })?;
        Ok(Self {
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            stop,
            server: Some(server),
        })
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn finish(mut self) -> Result<Vec<Value>> {
        self.stop.store(true, Ordering::Release);
        self.server
            .take()
            .expect("server exists")
            .join()
            .map_err(|_| "scripted engine assertion failed")?
    }
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

pub fn request(stream: &mut TcpStream) -> Result<Value> {
    let mut reader = BufReader::new(stream);
    let mut headers = (&mut reader).take(MAX_HEADERS as u64);
    let mut line = String::new();
    headers.read_line(&mut line)?;
    assert_eq!(line.trim_end(), "POST /v1/chat/completions HTTP/1.1");
    let mut content_length = None;
    loop {
        line.clear();
        if headers.read_line(&mut line)? == 0 {
            return Err("unterminated test headers".into());
        }
        if line == "\r\n" {
            break;
        }
        let (k, v) = line.split_once(':').ok_or("malformed test header")?;
        assert!(
            !["authorization", "cookie", "proxy-authorization"]
                .iter()
                .any(|h| k.eq_ignore_ascii_case(h))
        );
        if k.eq_ignore_ascii_case("content-length") {
            assert!(content_length.replace(v.trim().parse::<usize>()?).is_none());
        }
    }
    let len = content_length
        .filter(|size| (1..=MAX_BODY).contains(size))
        .ok_or("test body outside configured bound")?;
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
