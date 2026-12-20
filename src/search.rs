use crate::{
    Result,
    chat::{safe, sensitive},
};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
const LIMIT: u64 = 2 * 1024 * 1024;
fn skip(p: &Path) -> bool {
    p.iter().any(|s| {
        matches!(
            s.to_string_lossy().to_ascii_lowercase().as_str(),
            ".git" | "target" | "node_modules" | "dist" | "build" | ".venv" | "__pycache__"
        ) || sensitive(Path::new(s))
    })
}
fn load(p: &Path) -> Option<String> {
    let f = crate::windows::regular(p).ok()?;
    if f.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    f.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT || bytes.iter().any(|b| matches!(b,0..=8|14..=31)) {
        return None;
    }
    String::from_utf8(bytes).ok()
}
pub fn search(root: &Path, args: &Value, cancel: &AtomicBool) -> Result<String> {
    let q = args["query"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 2048)
        .ok_or("Informe uma busca de até 2048 bytes")?;
    let pattern = regex::RegexBuilder::new(q)
        .size_limit(2 << 20)
        .build()
        .or_else(|_| regex::Regex::new(&regex::escape(q)))?;
    let limit = args["max_results"].as_u64().unwrap_or(40).clamp(1, 100) as usize;
    let root = safe(root, ".")?;
    let start = args["path"].as_str().unwrap_or(".");
    safe(&root, start)?;
    let mut todo = vec![PathBuf::from(start)];
    let mut out = String::new();
    let mut count = 0;
    while let Some(relative) = todo.pop() {
        if cancel.load(Ordering::Acquire) {
            return Err("Busca interrompida".into());
        }
        if skip(&relative) {
            continue;
        }
        let Some(name) = relative.to_str() else {
            continue;
        };
        let Ok(path) = safe(&root, name) else {
            continue;
        };
        let Ok(actual) = path.canonicalize() else {
            continue;
        };
        let Ok(rel) = actual.strip_prefix(&root) else {
            continue;
        };
        if skip(rel) {
            continue;
        }
        if actual.is_dir() {
            let Ok(dir) = fs::read_dir(&actual) else {
                continue;
            };
            for e in dir.flatten() {
                if cancel.load(Ordering::Acquire) {
                    return Err("Busca interrompida".into());
                }
                todo.push(rel.join(e.file_name()))
            }
            continue;
        }
        let Some(text) = load(&actual) else { continue };
        for (idx, line) in text.lines().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return Err("Busca interrompida".into());
            }
            let Some(hit) = pattern.find(line) else {
                continue;
            };
            let start = line.floor_char_boundary(hit.start().saturating_sub(90));
            let snippet: String = line[start..].trim().chars().take(240).collect();
            let item = format!("{}:{}: {}\n", rel.display(), idx + 1, snippet);
            if out.len() + item.len() > 16200 || count == limit {
                out.push_str("[Limite atingido. Refine a busca.]");
                return Ok(out);
            }
            out.push_str(&item);
            count += 1;
        }
    }
    if count == 0 {
        out.push_str("Nenhuma ocorrência nos arquivos elegíveis.")
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn sensitive_binary_skipped() {
        let d = std::env::temp_dir().join(format!("search-{}", crate::stamp()));
        fs::create_dir(&d).unwrap();
        for name in [
            ".env",
            ".ENV.dev",
            "cert.PEM",
            "ssh.key",
            "ID_RSA.pub",
            "credentials.json",
            "secrets.yaml",
        ] {
            fs::write(d.join(name), "find hidden").unwrap();
        }
        for ignored in [".venv", "__pycache__"] {
            fs::create_dir(d.join(ignored)).unwrap();
            fs::write(d.join(ignored).join("foo.py"), "find hidden").unwrap();
        }
        fs::create_dir(d.join("target")).unwrap();
        fs::write(d.join("target/lib.rs"), "find hidden").unwrap();
        fs::write(d.join("binary.bin"), b"find hidden\0").unwrap();
        fs::write(d.join("lib.rs"), "header\nfind visible\nfind again").unwrap();
        fs::hard_link(d.join(".env"), d.join("alias.txt")).unwrap();
        fs::write(
            d.join("huge.txt"),
            format!("find hidden{}", "x".repeat(LIMIT as usize)),
        )
        .unwrap();
        let c = AtomicBool::new(false);
        let out = search(&d, &json!({"query":"find\\s+"}), &c).unwrap();
        assert_eq!(out, "lib.rs:2: find visible\nlib.rs:3: find again\n");
        assert!(search(&d, &json!({"query":"find","path":"../"}), &c).is_err());
        assert!(
            !search(&d, &json!({"query":"find","path":".env"}), &c)
                .unwrap()
                .contains("hidden")
        );
        assert_eq!(
            search(&d, &json!({"query":"find","max_results":1}), &c)
                .unwrap()
                .matches("lib.rs:")
                .count(),
            1
        );
        fs::remove_dir_all(d).unwrap();
    }
}
