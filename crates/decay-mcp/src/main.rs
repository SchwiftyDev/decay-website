//! `decay-mcp`: the MCP adapter over the headless document host (I9).
//!
//! **It holds no key and no token.** The document it edits belongs to the caller's project; the process it drives is
//! `decaydocd`, which opens, reads, applies `doc::document_op` values and saves through the engine's own codec. The
//! adapter's whole job is translation: an MCP tool call becomes a line of the host's protocol, the host's sentence becomes
//! the tool result. A grant is a file the host reads on every mutation, so revoking it is deleting a file and the next
//! call is refused with `grant-required <scope>`.
//!
//! **Why stdio and a child process.** The host is the only thing that links the document codec, and an adapter that
//! embedded it would need the engine's build. The child owns the document; the adapter owns the conversation. Nothing
//! listens on a port, which is stricter than the loopback address the plan sketched.
//!
//! Usage:
//!   decay-mcp --host <decaydocd path> [--grant <file>] [--scope <scope>] [--document <path>]
//!
//! Speaking JSON-RPC on stdin/stdout: `initialize`, `tools/list`, `tools/call`, `ping`. Logs go to stderr, because stdout
//! is the protocol.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

/// One line of the host, and the answers up to the end of that response.
struct Host {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Host {
    fn spawn(program: &str, grant: Option<&str>, scope: &str) -> std::io::Result<Self> {
        let mut command = Command::new(program);
        if let Some(grant) = grant {
            command.arg("--grant").arg(grant);
        }
        command.arg("--scope").arg(scope);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().expect("stdin was piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout was piped"));
        let mut host = Self {
            child,
            stdin,
            stdout,
        };
        // The host greets with its document's state; reading it now means the first tool call cannot race the greeting.
        let _greeting = host.read_response()?;
        Ok(host)
    }

    fn read_response(&mut self) -> std::io::Result<Vec<String>> {
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                break;
            }
            let trimmed = line.trim_end().to_owned();
            let terminal =
                trimmed.starts_with("ok") || trimmed.starts_with("err") || trimmed == "end";
            lines.push(trimmed);
            if terminal {
                break;
            }
        }
        Ok(lines)
    }

    fn call(&mut self, request: &str) -> std::io::Result<Vec<String>> {
        self.stdin.write_all(request.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        self.read_response()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"quit\n");
        let _ = self.stdin.flush();
        let _ = self.child.wait();
    }
}

struct Adapter {
    host: Host,
    document: Option<String>,
}

impl Adapter {
    fn execute(&mut self, name: &str, arguments: &Value) -> Result<String, String> {
        match name {
            "doc_open" => {
                let path = arguments
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or("doc_open needs a `path`")?;
                let lines = self
                    .host
                    .call(&format!("open {path}"))
                    .map_err(|error| error.to_string())?;
                let answer = checked(lines)?;
                self.document = Some(path.to_owned());
                Ok(answer)
            }
            "doc_read" => {
                let lines = self.host.call("read").map_err(|error| error.to_string())?;
                checked(lines)
            }
            "doc_hash" => {
                let lines = self.host.call("hash").map_err(|error| error.to_string())?;
                checked(lines)
            }
            "doc_apply" => {
                let ops = arguments
                    .get("ops")
                    .and_then(Value::as_array)
                    .ok_or("doc_apply needs an `ops` array")?;
                let mut answers = Vec::new();
                for op in ops {
                    let request = request_for(op)?;
                    let lines = self
                        .host
                        .call(&request)
                        .map_err(|error| error.to_string())?;
                    if lines.first().is_some_and(|line| line.starts_with("err")) {
                        return Err(join(&lines));
                    }
                    answers.push(join(&lines));
                }
                Ok(answers.join("\n"))
            }
            "doc_save" => {
                let request = match arguments.get("path").and_then(Value::as_str) {
                    Some(path) => format!("save-as {path}"),
                    None => "save".to_owned(),
                };
                let lines = self
                    .host
                    .call(&request)
                    .map_err(|error| error.to_string())?;
                checked(lines)
            }
            other => Err(format!("unknown tool `{other}`")),
        }
    }
}

fn join(lines: &[String]) -> String {
    lines.join("\n")
}

/// The host's refusal is the caller's refusal: a response that starts with `err` must not be reported as a successful
/// tool result, or an agent would believe a revoked grant had saved a document.
fn checked(lines: Vec<String>) -> Result<String, String> {
    if lines.first().is_some_and(|line| line.starts_with("err")) {
        Err(join(&lines))
    } else {
        Ok(join(&lines))
    }
}

/// One `doc_apply` entry as the host's line. The two kinds an agent needs are `set` and `add`; anything else is refused
/// by name rather than silently ignored, because an op a caller believes it applied is worse than one it knows it did
/// not.
fn request_for(op: &Value) -> Result<String, String> {
    let kind = op
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("an op needs a `kind`")?;
    let hex = |field: &str| -> Result<String, String> {
        op.get(field)
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| format!("an op needs `{field}`"))
    };
    match kind {
        "set" => {
            let node = hex("node")?;
            let (hi, lo) = split_node(&node)?;
            let owner = op.get("owner").and_then(Value::as_str).unwrap_or_default();
            let field = hex("field")?;
            let value = op.get("value").and_then(Value::as_str).unwrap_or_default();
            Ok(format!("set {hi} {lo} {owner} {field} {value}"))
        }
        "add" => {
            let kind = hex("node_kind")?;
            match op.get("parent").and_then(Value::as_str) {
                Some(parent) => {
                    let (hi, lo) = split_node(parent)?;
                    Ok(format!("add {hi} {lo} {kind}"))
                }
                None => Ok(format!("add 0 0 - {kind}")),
            }
        }
        other => Err(format!(
            "unknown op kind `{other}`; this adapter applies `set` and `add`"
        )),
    }
}

fn split_node(node: &str) -> Result<(String, String), String> {
    let (hi, lo) = node
        .split_once(':')
        .ok_or_else(|| format!("a node is `<hi>:<lo>` hex, not `{node}`"))?;
    Ok((hi.to_owned(), lo.to_owned()))
}

fn tools() -> Value {
    json!([
        {
            "name": "doc_open",
            "description": "Open a .cbnodes document in the headless host. Answers the node count and the document hash.",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}
        },
        {
            "name": "doc_read",
            "description": "Read the open document: one line per node with its guid, kind and name.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "doc_apply",
            "description": "Apply document ops in order (`set` a field, `add` a node). A mutation needs the grant.",
            "inputSchema": {"type": "object", "properties": {"ops": {"type": "array", "items": {"type": "object"}}}, "required": ["ops"]}
        },
        {
            "name": "doc_save",
            "description": "Save the open document, or save it as `path`. A mutation needs the grant.",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}
        },
        {
            "name": "doc_hash",
            "description": "The open document's hash, which is what a caller compares before and after an edit.",
            "inputSchema": {"type": "object", "properties": {}}
        }
    ])
}

// A pipe is block-buffered, so a response has to be flushed by hand: a JSON-RPC client waits for the newline and would
// wait for the buffer to fill instead.
fn write_line(body: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{body}");
    let _ = out.flush();
}

fn respond(id: &Value, result: Value) {
    write_line(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn respond_error(id: &Value, code: i64, message: &str) {
    write_line(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
}

fn main() {
    let mut program = String::from("decaydocd");
    let mut grant: Option<String> = None;
    let mut scope = String::from("project:salvage:write");
    let mut document: Option<String> = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(flag) = arguments.next() {
        match flag.as_str() {
            "--host" => program = arguments.next().unwrap_or(program),
            "--grant" => grant = arguments.next(),
            "--scope" => scope = arguments.next().unwrap_or(scope),
            "--document" => document = arguments.next(),
            other => {
                eprintln!("decay-mcp: unknown argument '{other}'");
                std::process::exit(2);
            }
        }
    }

    let host = match Host::spawn(&program, grant.as_deref(), &scope) {
        Ok(host) => host,
        Err(error) => {
            eprintln!("decay-mcp: cannot start {program}: {error}");
            std::process::exit(2);
        }
    };
    let mut adapter = Adapter { host, document };
    if let Some(path) = adapter.document.clone() {
        match adapter.execute("doc_open", &json!({ "path": path })) {
            Ok(answer) => eprintln!("decay-mcp: {answer}"),
            Err(error) => eprintln!("decay-mcp: {error}"),
        }
    }

    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            eprintln!("decay-mcp: not JSON: {line}");
            continue;
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match method {
            "initialize" => respond(
                &id,
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "decay-mcp", "version": env!("CARGO_PKG_VERSION")}
                }),
            ),
            "notifications/initialized" => {}
            "ping" => respond(&id, json!({})),
            "tools/list" => respond(&id, json!({"tools": tools()})),
            "tools/call" => {
                let name = request
                    .get("params")
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let empty = json!({});
                let arguments = request
                    .get("params")
                    .and_then(|params| params.get("arguments"))
                    .unwrap_or(&empty);
                match adapter.execute(&name, arguments) {
                    Ok(text) => respond(
                        &id,
                        json!({"content": [{"type": "text", "text": text}], "isError": false}),
                    ),
                    Err(text) => respond(
                        &id,
                        json!({"content": [{"type": "text", "text": text}], "isError": true}),
                    ),
                }
            }
            other => respond_error(&id, -32601, &format!("method not found: {other}")),
        }
    }
}
