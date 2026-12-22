use std::io::Read;
mod index;
mod parse;
mod report;

use index::Index;
use parse::Parsers;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Write},
    path::PathBuf,
};

struct App {
    root: PathBuf,
    base: Option<Index>,
    current: Index,
    parsers: Parsers,
}
impl App {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        let args = args.as_object().ok_or("argumentos inválidos")?;
        let allowed: &[&str] = match tool {
            "project_index" => &["busca", "inicio"],
            "impact_analysis" => &["arquivo", "inicio"],
            "code_audit" => &["arquivo", "simbolos", "inicio"],
            _ => return Err("ferramenta desconhecida".into()),
        };
        if args.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err("campo desconhecido".into());
        }
        let field = |key: &str| -> Result<&str, String> {
            let Some(a) = args.get(key) else {
                return Ok("");
            };
            a.as_str()
                .filter(|s| s.len() <= 512 && !s.chars().any(char::is_control))
                .ok_or_else(|| "texto inválido".into())
        };
        let offset = match args.get("inicio") {
            Some(n) => usize::try_from(n.as_u64().ok_or("início inválido")?)
                .map_err(|_| "início inválido")?,
            None => 0,
        };
        let file = field("arquivo")?.replace('\\', "/");
        let symbols = field("simbolos")?;
        if !symbols.is_empty()
            && (symbols.split(',').count() > 8
                || symbols.split(',').any(|s| {
                    let s = s.trim();
                    s.len() > 120
                        || s.is_empty()
                        || !s
                            .chars()
                            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                }))
        {
            return Err("use até oito identificadores separados por vírgulas".into());
        }
        self.current = Index::scan(&self.root, &self.current.files, &mut self.parsers)
            .map_err(|e| e.to_string())?;
        Ok(match tool {
            "project_index" => report::lookup(&self.current, field("busca")?, offset),
            "impact_analysis" => report::impact(&self.current, &file, offset),
            _ => report::audit(&self.current, self.base.as_ref(), &file, symbols, offset),
        })
    }
}
fn tool(name: &str, fields: &[&str], mandatory: &[&str]) -> Value {
    let props = fields
        .iter()
        .map(|&key| {
            (
                key.to_string(),
                json!({"type":if key=="inicio"{"integer"}else{"string"}}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    json!({"name":name,"description":name,"inputSchema":{"type":"object","properties":props,"required":mandatory,"additionalProperties":false}})
}
fn rpc(app: &mut App, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?;
    let params = &msg["params"];
    let result = match msg["method"].as_str()? {
        "initialize" => {
            json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"inspecao","version":"0.1.0"}})
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools":[tool("project_index",&["busca","inicio"],&[]),tool("impact_analysis",&["arquivo","inicio"],&["arquivo"]),tool("code_audit",&["arquivo","simbolos","inicio"],&[])]})
        }
        "tools/call" => {
            let empty = json!({});
            let output = app.call(
                params["name"].as_str().unwrap_or(""),
                params.get("arguments").unwrap_or(&empty),
            );
            let (bad, body) = match output {
                Ok(v) if v.to_string().len() <= 7350 => (false, v.to_string()),
                Ok(_) => (
                    true,
                    "Resultado grande. Restrinja a busca, o arquivo ou os símbolos.".to_owned(),
                ),
                Err(e) => (true, e),
            };
            json!({"content":[{"type":"text","text":body}],"isError":bad})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Método desconhecido"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<_> = env::args().skip(1).collect();
    if a.len() < 2 || a.len() > 4 {
        return Err("uso: gume-inspecao <index|impact|audit|mcp> PASTA [ARGS_JSON] [BASE] ou mcp PASTA [BASE]".into());
    }
    let root = index::root(&a[1])?;
    let mcp = a[0] == "mcp";
    let mut parsers = Parsers::default();
    let base = if let Some(p) = a.get(if mcp { 2 } else { 3 }) {
        Some(Index::scan(
            &index::root(p)?,
            &Default::default(),
            &mut parsers,
        )?)
    } else {
        None
    };
    let mut app = App {
        root,
        base,
        current: Index::default(),
        parsers,
    };
    if !mcp {
        let tool = match a[0].as_str() {
            "index" => "project_index",
            "impact" => "impact_analysis",
            "audit" => "code_audit",
            _ => return Err("comando desconhecido".into()),
        };
        let args = serde_json::from_str(a.get(2).map_or("{}", String::as_str))?;
        println!("{}", serde_json::to_string_pretty(&app.call(tool, &args)?)?);
        return Ok(());
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut buf = Vec::new();
        let n = std::io::Read::by_ref(&mut input)
            .take(65537)
            .read_until(b'\n', &mut buf)?;
        if n == 0 || n > 65536 {
            break;
        }
        let msg: Value = serde_json::from_slice(&buf)?;
        if let Some(response) = rpc(&mut app, &msg) {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}
