use crate::parse::{self, Entry, Parsers};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
pub type Map = BTreeMap<String, Arc<Entry>>;
pub type Set = BTreeSet<String>;
pub const LIMIT: usize = 2 * 1024 * 1024;
fn unsafe_path(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 || meta.file_attributes() & 0x1000 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}
pub fn root(p: &str) -> io::Result<PathBuf> {
    if p.starts_with(r"\\") || p.starts_with("//") {
        return Err(io::Error::other("use um projeto local"));
    }
    let p = fs::canonicalize(p)?;
    if !p.is_dir() || p.parent().is_none() || unsafe_path(&fs::symlink_metadata(&p)?) {
        return Err(io::Error::other("raiz inválida"));
    }
    Ok(p)
}
pub fn ignored(name: &str) -> bool {
    let s = name.to_ascii_lowercase();
    s.starts_with('.')
        || s.len() > 220
        || s.chars().any(char::is_control)
        || matches!(
            s.as_str(),
            "target"
                | "node_modules"
                | "build"
                | "dist"
                | "vendor"
                | "coverage"
                | "__pycache__"
                | "venv"
                | "backups"
                | "history"
                | "historico"
                | "memorias"
                | "conhecimento"
                | "cache"
                | "logs"
                | "private"
        )
        || [
            "secret",
            "credential",
            "password",
            "private_key",
            "apikey",
            "api_key",
            "access_token",
        ]
        .iter()
        .any(|x| s.contains(x))
        || s.ends_with(".min.js")
}
#[derive(Default)]
pub struct Index {
    pub files: Map,
    pub skipped: usize,
    pub excluded: usize,
    pub parsed: usize,
    pub bytes: usize,
    pub rev: BTreeMap<String, Set>,
    pub deps: BTreeMap<String, Set>,
    pub stamp: String,
}
fn load(base: &Path, file: &Path, meta: &fs::Metadata) -> io::Result<String> {
    if meta.len() > LIMIT as u64 || !fs::canonicalize(file)?.starts_with(base) {
        return Err(io::Error::other("fora dos limites"));
    }
    let mut opt = fs::OpenOptions::new();
    opt.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opt.custom_flags(0x00200000).share_mode(1);
    }
    let f = opt.open(file)?;
    if unsafe_path(&f.metadata()?) || !f.metadata()?.is_file() {
        return Err(io::Error::other("link"));
    }
    let mut body = String::new();
    f.take(LIMIT as u64 + 1).read_to_string(&mut body)?;
    if body.len() > LIMIT || body.contains('\0') {
        return Err(io::Error::other("formato"));
    }
    Ok(body)
}
impl Index {
    pub fn scan(base: &Path, old: &Map, parsers: &mut Parsers) -> io::Result<Self> {
        let mut next = Self::default();
        let mut pending = vec![(base.to_owned(), 0usize)];
        let mut seen = 0;

        while let Some((dir, depth)) = pending.pop() {
            if depth > 64 {
                return Err(io::Error::other("profundidade acima de 64"));
            }
            let items = match fs::read_dir(&dir) {
                Ok(i) => i,
                Err(e) if dir == base => return Err(e),
                Err(_) => {
                    next.skipped += 1;
                    continue;
                }
            };
            for item in items {
                seen += 1;
                if seen > 200000 {
                    return Err(io::Error::other("mais de 200 mil entradas"));
                }
                let Ok(item) = item else {
                    next.skipped += 1;
                    continue;
                };
                let path = item.path();
                let Some(name) = path.file_name().and_then(|x| x.to_str()) else {
                    next.skipped += 1;
                    continue;
                };
                if ignored(name) {
                    next.excluded += 1;
                    continue;
                }
                let Ok(m) = fs::symlink_metadata(&path) else {
                    next.skipped += 1;
                    continue;
                };
                if unsafe_path(&m) {
                    next.skipped += 1;
                    continue;
                }
                if m.is_dir() {
                    pending.push((path, depth + 1));
                    continue;
                }
                if !m.is_file() || parse::language(name).is_none() {
                    continue;
                }
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let Ok(source) = load(base, &path, &m) else {
                    next.skipped += 1;
                    continue;
                };
                next.bytes += source.len();
                if next.bytes > 128 * 1024 * 1024 || next.files.len() >= 40000 {
                    return Err(io::Error::other(
                        "selecione um subprojeto: limite de 128 MiB ou 40 mil fontes",
                    ));
                }
                let digest = parse::hash(source.as_bytes());
                let entry = if let Some(e) = old.get(&rel).filter(|e| e.hash == digest) {
                    e.clone()
                } else {
                    next.parsed += 1;
                    let Some(e) = parsers.parse(&rel, &source, digest) else {
                        next.skipped += 1;
                        continue;
                    };
                    Arc::new(e)
                };
                next.files.insert(rel, entry);
            }
        }
        next.link();
        Ok(next)
    }
    pub fn link(&mut self) {
        let next = self;
        next.deps.clear();
        next.rev.clear();
        let mut sha = Sha256::new();
        for (file, e) in &next.files {
            sha.update(file.as_bytes());
            sha.update([0]);
            sha.update(e.hash.as_bytes());
            for dep in &e.imports {
                if let Some(target) = resolve(file, dep, &next.files).filter(|p| p != file) {
                    next.rev
                        .entry(target.clone())
                        .or_default()
                        .insert(file.clone());
                    next.deps.entry(file.clone()).or_default().insert(target);
                }
            }
        }
        next.stamp = format!("{:x}", sha.finalize());
    }
    pub fn stats(&self) -> Value {
        json!({"fontes":self.files.len(),"bytes":self.bytes,"reanalisados":self.parsed,"reutilizados":self.files.len()-self.parsed,
      "simbolos":self.files.values().map(|e|e.symbols.len()).sum::<usize>(),"arestas":self.deps.values().map(Set::len).sum::<usize>(),
      "ignorados_por_politica":self.excluded,"omitidos":self.skipped,"sintaxe_parcial":self.files.values().filter(|e|e.incomplete).count(),
      "id_fontes":self.stamp})
    }
    pub fn affected(&self, files: &Set) -> Set {
        let mut visited = files.clone();
        let mut work: Vec<_> = files.iter().collect();
        while let Some(f) = work.pop() {
            for user in self.rev.get(f).into_iter().flatten() {
                if visited.insert(user.clone()) {
                    work.push(user)
                }
            }
        }
        visited.retain(|p| !files.contains(p));
        visited
    }
}
fn normalized(s: &str) -> Option<String> {
    let mut v = vec![];
    for name in s.split('/') {
        match name {
            "" | "." => (),
            ".." => {
                v.pop()?;
            }
            _ => v.push(name),
        }
    }
    Some(v.join("/"))
}
fn resolve(file: &str, raw: &str, files: &Map) -> Option<String> {
    let dir = file.rsplit_once('/').map_or("", |v| v.0);
    let mut bases = vec![];
    let lang = parse::language(file)?;
    let suffixes: &[&str] = match lang {
        "rust" => {
            if raw.ends_with(".rs") {
                let candidate = normalized(&format!("{dir}/{raw}"))?;
                return files.contains_key(&candidate).then_some(candidate);
            }
            let src = file
                .rsplit_once("src/")
                .map_or(String::new(), |(a, _)| format!("{a}src"));
            let path = raw.replace("::", "/");
            let path = path
                .strip_prefix("crate/")
                .or_else(|| path.strip_prefix("self/"))
                .unwrap_or(&path);
            let path = path.replace("super/", "../");
            if !raw.starts_with("crate::") {
                if !file.ends_with("mod.rs") {
                    bases.push(format!("{}/{path}", file.trim_end_matches(".rs")))
                }
                bases.push(format!("{dir}/{path}"))
            }
            bases.push(format!("{src}/{path}"));
            &[".rs", "/mod.rs"]
        }
        "python" => {
            let rest = raw.trim_start_matches('.');
            let up = (raw.len() - rest.len()).saturating_sub(1);
            let module = rest.replace('.', "/");
            bases.push(format!("{dir}/{}{module}", "../".repeat(up)));
            if rest == raw {
                bases.push(module)
            }
            &[".py", "/__init__.py"]
        }
        _ => {
            if !raw.starts_with('.') {
                return None;
            }
            bases.push(format!("{dir}/{raw}"));
            &[
                "",
                ".ts",
                ".tsx",
                ".js",
                ".jsx",
                ".mjs",
                ".cjs",
                "/index.ts",
                "/index.js",
                "/index.tsx",
            ]
        }
    };
    for b in bases {
        let Some(mut stem) = normalized(&b) else {
            continue;
        };
        for _ in 0..3 {
            for ext in suffixes {
                let candidate = format!("{stem}{ext}");
                if files.contains_key(&candidate) && candidate != file {
                    return Some(candidate);
                }
            }
            if lang != "rust" || !stem.contains('/') {
                break;
            }
            stem.truncate(stem.rfind('/').unwrap());
        }
    }
    None
}
