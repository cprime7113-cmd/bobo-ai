use crate::{Result, chat::safe, windows::regular};
use regex::Regex;
use serde_json::{Value, json};
use std::{io::Read, path::Path, sync::LazyLock};

const MANIFEST_LIMIT: usize = 64 * 1024;
const LOCK_LIMIT: usize = 384 * 1024;
const MAX_DEPS: usize = 20;

#[derive(Clone, Copy)]
enum Version<'a> {
    Resolved(&'a str),
    Pinned(&'a str),
    Requested(&'a str),
    Unavailable,
}

impl Version<'_> {
    fn item(self, name: &str) -> Value {
        match self {
            Self::Resolved(v) => json!({"name": name, "resolved": v}),
            Self::Pinned(v) => json!({"name": name, "pinned": v}),
            Self::Requested(v) => json!({"name": name, "requested": v}),
            Self::Unavailable => json!({"name": name, "version": null}),
        }
    }
}

#[derive(Default)]
struct Deps {
    items: Vec<Value>,
    truncated: bool,
}

impl Deps {
    fn add(&mut self, name: &str, version: Version<'_>) {
        let item = version.item(name);
        if self.items.contains(&item) {
            return;
        }
        if self.items.len() == MAX_DEPS {
            self.truncated = true;
        } else {
            self.items.push(item);
        }
    }

    fn report(self, ecosystem: &str, language: Value) -> Value {
        json!({
            "ecosystem": ecosystem,
            "language": language,
            "dependencies": self.items,
            "truncated": self.truncated
        })
    }
}

fn read_manifest(folder: &Path, name: &str, limit: usize) -> Result<Option<String>> {
    let path = safe(folder, name)?;
    let mut file = match regular(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let mut bytes = Vec::new();
    file.by_ref()
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Manifesto acima do limite".into());
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    Ok(Some(std::str::from_utf8(bytes)?.to_owned()))
}

/// A bounded, local-only summary. Never return file contents, paths, URLs,
/// registry details or arbitrary strings from manifests.
pub(crate) fn inspect(folder: &Path) -> Result<String> {
    // Fail explicitly for an invalid project root, rather than looking like an empty project.
    safe(folder, ".")?;
    let mut unavailable = Vec::new();
    let mut read = |name, limit| match read_manifest(folder, name, limit) {
        Ok(text) => text,
        Err(_) => {
            unavailable.push(name);
            None
        }
    };
    let mut ecosystems = Vec::new();
    if let Some(manifest) = read("Cargo.toml", MANIFEST_LIMIT) {
        let lock = read("Cargo.lock", LOCK_LIMIT);
        ecosystems.push(cargo(&manifest, lock.as_deref()));
    }
    let package_json = read("package.json", MANIFEST_LIMIT);
    let pyproject = read("pyproject.toml", MANIFEST_LIMIT);
    let requirements = read("requirements.txt", MANIFEST_LIMIT);
    let gomod = read("go.mod", MANIFEST_LIMIT);
    if let Some(manifest) = package_json {
        match serde_json::from_str::<Value>(&manifest) {
            Ok(v) if v.is_object() => ecosystems.push(node(&v)),
            _ => unavailable.push("package.json"),
        }
    }
    if pyproject.is_some() || requirements.is_some() {
        ecosystems.push(python(pyproject.as_deref(), requirements.as_deref()));
    }
    if let Some(module) = gomod {
        ecosystems.push(go(&module));
    }
    Ok(serde_json::to_string(&json!({
        "ecosystems": ecosystems,
        "unavailable": unavailable,
        "notes": "resolved = Cargo.lock; pinned = manifesto, nao lock; requested = restricao; null = nao determinado. Resumo parcial, nao inclui URLs nem segredos. Nao copie nomes privados para buscas."
    }))?)
}

fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes().any(|b| b.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn package_name(s: &str) -> bool {
    if let Some(scoped) = s.strip_prefix('@') {
        s.len() <= 80
            && scoped
                .split_once('/')
                .is_some_and(|(scope, pkg)| plain_name(scope) && plain_name(pkg))
    } else {
        plain_name(s)
    }
}

fn exact(s: &str) -> Option<&str> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^v?[0-9]+(?:\.[0-9]+){0,3}(?:\.?(?:a|b|rc|post|dev)[0-9]+)*(?:[-+][0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?(?:\+[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$")
            .expect("version pattern")
    });
    (s.len() <= 56 && VERSION.is_match(s)).then_some(s)
}

fn restriction(s: &str) -> Option<&str> {
    static REQ: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?x)^
            [<>=~^!]{0,2}\s*
            (?:[vV]?[0-9]+(?:\.(?:[0-9]+|[xX*])){0,3}(?:(?:a|b|rc)[0-9]+)?(?:[.+-][0-9A-Za-z*]+)*|[xX*])
            (?:
                (?:\s*,\s*|\s*\|\|\s*|\s+-\s+|\s+)
                [<>=~^!]{0,2}\s*
                (?:[vV]?[0-9]+(?:\.(?:[0-9]+|[xX*])){0,3}(?:(?:a|b|rc)[0-9]+)?(?:[.+-][0-9A-Za-z*]+)*|[xX*])
            )*
            $",
        )
        .expect("restriction pattern")
    });
    let s = s.trim();
    (s.len() <= 80 && s.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) && REQ.is_match(s))
        .then_some(s)
}

fn exact_semver(raw: &str) -> Option<&str> {
    static SEMVER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$")
            .expect("semver pattern")
    });
    (raw.len() <= 56 && SEMVER.is_match(raw)).then_some(raw)
}

fn declared<'a>(raw: &'a str, exact_prefix: &str) -> Version<'a> {
    let raw = raw.trim();
    let pinned = raw.strip_prefix(exact_prefix).and_then(|s| {
        if exact_prefix == "==" {
            exact(s.trim())
        } else {
            exact_semver(s.trim())
        }
    });
    if let Some(v) = pinned {
        Version::Pinned(v)
    } else if let Some(v) = restriction(raw) {
        Version::Requested(v)
    } else {
        Version::Unavailable
    }
}

// Read only the subset shared by generated lockfiles and mainstream shallow
// manifests. Unsupported expressions are omitted, never interpreted as versions.
fn records(text: &str) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut chars = text.chars().peekable();
    let mut quote: Option<(char, bool)> = None;
    let mut depth = 0usize;
    let mut unsupported = false;
    while let Some(ch) = chars.next() {
        if let Some((delimiter, multiline)) = quote {
            row.push(ch);
            if ch == '\\' && delimiter == '"' {
                if let Some(escaped) = chars.next() {
                    row.push(escaped);
                }
            } else if ch == delimiter {
                if !multiline {
                    quote = None;
                } else {
                    let mut look = chars.clone();
                    if look.next() == Some(delimiter) && look.next() == Some(delimiter) {
                        chars.next();
                        chars.next();
                        quote = None;
                    }
                }
            }
        } else {
            match ch {
                '"' | '\'' => {
                    let mut look = chars.clone();
                    let multiline = look.next() == Some(ch) && look.next() == Some(ch);
                    if multiline {
                        chars.next();
                        chars.next();
                        unsupported = true;
                    }
                    quote = Some((ch, multiline));
                    row.push(ch);
                }
                '#' => {
                    while chars.peek().is_some_and(|&c| c != '\n') {
                        chars.next();
                    }
                }
                '[' | '{' => {
                    depth += 1;
                    row.push(ch);
                }
                ']' | '}' => {
                    depth = depth.saturating_sub(1);
                    row.push(ch);
                }
                '\n' if depth == 0 => {
                    if !unsupported && !row.trim().is_empty() {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                    unsupported = false;
                }
                _ => row.push(ch),
            }
        }
    }
    if quote.is_none() && depth == 0 && !unsupported && !row.trim().is_empty() {
        rows.push(row);
    }
    rows
}

fn field(row: &str) -> Option<(&str, &str)> {
    let (key, val) = row.split_once('=')?;
    let key = key.trim();
    Some((quoted(key).unwrap_or(key), val.trim()))
}

fn quoted(raw: &str) -> Option<&str> {
    let q = raw.as_bytes().first().copied()?;
    if !matches!(q, b'"' | b'\'') {
        return None;
    }
    let inner = raw.get(1..)?.strip_suffix(q as char)?;
    (!inner.contains([q as char, '\\', '\n', '\r'])).then_some(inner)
}

// Split shallow arrays/inline tables without treating commas in quoted
// values or nested expressions as separators.
fn elements(raw: &str, open: char, close: char) -> Vec<&str> {
    let Some(raw) = raw
        .strip_prefix(open)
        .and_then(|inner| inner.strip_suffix(close))
    else {
        return Vec::new();
    };
    let mut result = Vec::new();
    let mut start = 0;
    let mut nesting = 0usize;
    let mut escaped = false;
    let mut quote = None;
    for (pos, ch) in raw.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '[' | '{' => nesting += 1,
                ']' | '}' => nesting = nesting.saturating_sub(1),
                ',' if nesting == 0 => {
                    result.push(raw[start..pos].trim());
                    start = pos + 1;
                }
                _ => {}
            }
        }
    }
    if start < raw.len() {
        result.push(raw[start..].trim());
    }
    result
}

#[derive(Default)]
struct CargoDep<'a> {
    key: &'a str,
    package: Option<&'a str>,
    version: Option<&'a str>,
}

#[derive(Default)]
struct LockPackage<'a> {
    name: &'a str,
    version: &'a str,
    source: bool,
    deps: Vec<&'a str>,
}

fn locked_packages(rows: &[String]) -> Vec<LockPackage<'_>> {
    let mut packages = Vec::<LockPackage<'_>>::new();
    let mut package = false;
    for row in rows {
        let row = row.trim();
        if row.starts_with('[') {
            package = row == "[[package]]";
            if package {
                packages.push(LockPackage::default());
            }
            continue;
        }
        if !package {
            continue;
        }
        let p = packages.last_mut().expect("package record");
        match field(row) {
            Some(("name", v)) => p.name = quoted(v).unwrap_or(""),
            Some(("version", v)) => p.version = quoted(v).unwrap_or(""),
            Some(("source", _)) => p.source = true,
            Some(("dependencies", v)) => {
                p.deps = elements(v, '[', ']')
                    .into_iter()
                    .filter_map(quoted)
                    .collect();
            }
            _ => {}
        }
    }
    packages.retain(|p| plain_name(p.name) && exact(p.version).is_some());
    packages
}

fn dependency_version<'a>(
    root: &LockPackage<'a>,
    packages: &[LockPackage<'a>],
    name: &str,
) -> Option<&'a str> {
    let mut versions = root
        .deps
        .iter()
        .filter_map(|edge| {
            let mut words = edge.split_ascii_whitespace();
            (words.next()? == name).then(|| words.next())
        })
        .map(|reference| {
            if let Some(explicit) = reference {
                let explicit = exact(explicit)?;
                return packages
                    .iter()
                    .any(|p| p.name == name && p.version == explicit)
                    .then_some(explicit);
            }
            let mut matches = packages
                .iter()
                .filter(|p| p.name == name)
                .map(|p| p.version);
            let first = matches.next()?;
            matches.all(|version| version == first).then_some(first)
        });
    let first = versions.next()??;
    versions
        .all(|version| version == Some(first))
        .then_some(first)
}

fn direct_section(section: &str) -> bool {
    const SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    SECTIONS.contains(&section)
        || (section.starts_with("target.")
            && section
                .rsplit_once('.')
                .is_some_and(|(_, suffix)| SECTIONS.contains(&suffix)))
}

fn cargo(manifest: &str, lock: Option<&str>) -> Value {
    let rows = records(manifest);
    let mut section = "";
    let (mut name, mut version, mut edition, mut rust) = (None, None, None, None);
    let mut deps = Vec::new();
    for row in &rows {
        let row = row.trim();
        if let Some(header) = row.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = header;
            continue;
        }
        let Some((key, value)) = field(row) else {
            continue;
        };
        if section == "package" {
            match key {
                "name" => name = quoted(value).filter(|v| plain_name(v)),
                "version" => version = quoted(value).and_then(exact),
                "edition" => edition = quoted(value).and_then(exact),
                "rust-version" => rust = quoted(value).and_then(exact),
                _ => {}
            }
        } else if direct_section(section) && plain_name(key) {
            let mut dep = CargoDep {
                key,
                version: quoted(value),
                ..CargoDep::default()
            };
            for item in elements(value, '{', '}') {
                match field(item) {
                    Some(("package", p)) => dep.package = quoted(p),
                    Some(("version", v)) => dep.version = quoted(v),
                    _ => {}
                }
            }
            deps.push(dep);
        } else if let Some((table, alias)) = section.rsplit_once('.')
            && direct_section(table)
        {
            let alias = quoted(alias).unwrap_or(alias);
            if !plain_name(alias) {
                continue;
            }
            if deps.last().is_none_or(|d| d.key != alias) {
                deps.push(CargoDep {
                    key: alias,
                    ..CargoDep::default()
                });
            }
            let dep = deps.last_mut().expect("dependency table");
            match key {
                "package" => dep.package = quoted(value),
                "version" => dep.version = quoted(value),
                _ => {}
            }
        }
    }
    let lock_rows = lock.map(records).unwrap_or_default();
    let packages = locked_packages(&lock_rows);
    let mut roots = packages
        .iter()
        .filter(|p| !p.source && Some(p.name) == name && version.is_none_or(|v| v == p.version));
    let root = roots.next().filter(|_| roots.next().is_none());

    let mut result = Deps::default();
    for dep in deps {
        let name = dep.package.unwrap_or(dep.key);
        if !plain_name(name) {
            continue;
        }
        let version = root
            .and_then(|r| dependency_version(r, &packages, name))
            .map(Version::Resolved)
            .or_else(|| dep.version.map(|v| declared(v, "=")))
            .unwrap_or(Version::Unavailable);
        result.add(name, version);
    }
    result.report("Rust", json!({"edition": edition, "minimum_rust": rust}))
}

fn node(manifest: &Value) -> Value {
    let mut result = Deps::default();
    for group in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(deps) = manifest[group].as_object() {
            for (name, v) in deps {
                if package_name(name) {
                    result.add(
                        name,
                        v.as_str()
                            .map(|v| declared(v, ""))
                            .unwrap_or(Version::Unavailable),
                    );
                }
            }
        }
    }
    result.report(
        "Node",
        json!({"node": manifest["engines"]["node"].as_str().and_then(restriction)}),
    )
}

fn python_req(result: &mut Deps, raw: &str) {
    let raw = raw.split_once(';').map_or(raw, |(before, _)| before).trim();
    let raw = raw
        .split_once(" #")
        .map_or(raw, |(before, _)| before)
        .trim();
    let end = raw
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || "._-".contains(ch)))
        .unwrap_or(raw.len());
    let name = &raw[..end];
    if !name.starts_with(|ch: char| ch.is_ascii_alphanumeric()) || !plain_name(name) {
        return;
    }
    let mut spec = raw[end..].trim();
    if let Some(extras) = spec.strip_prefix('[') {
        let Some((_, rest)) = extras.split_once(']') else {
            return;
        };
        spec = rest.trim();
    }
    if let Some(parenthesized) = spec.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        spec = parenthesized.trim();
    }
    // A leading URL/path/flag can otherwise look like a bare dependency name.
    if spec.starts_with([':', '/', '\\']) || name.ends_with(['.', '-']) {
        return;
    }
    result.add(name, declared(spec, "=="));
}

fn python(manifest: Option<&str>, requirements: Option<&str>) -> Value {
    let mut result = Deps::default();
    let mut requirement = None;
    let rows = manifest.map(records).unwrap_or_default();
    let mut section = "";
    for row in &rows {
        let row = row.trim();
        if let Some(header) = row.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = header;
            continue;
        }
        let Some((key, raw)) = field(row) else {
            continue;
        };
        if section == "project" && key == "requires-python" {
            requirement = quoted(raw).and_then(restriction);
        } else if matches!(
            (section, key),
            ("project", "dependencies")
                | ("project.optional-dependencies", _)
                | ("build-system", "requires")
        ) {
            for spec in elements(raw, '[', ']').into_iter().filter_map(quoted) {
                python_req(&mut result, spec);
            }
        } else if matches!(
            section,
            "tool.poetry.dependencies" | "tool.poetry.dev-dependencies"
        ) && plain_name(key)
        {
            let v = quoted(raw).or_else(|| {
                elements(raw, '{', '}')
                    .into_iter()
                    .filter_map(field)
                    .find_map(|(k, value)| (k == "version").then(|| quoted(value)).flatten())
            });
            if key == "python" {
                if requirement.is_none() {
                    requirement = v.and_then(restriction);
                }
            } else {
                result.add(key, v.map_or(Version::Unavailable, |v| declared(v, "==")));
            }
        }
    }
    if let Some(requirements) = requirements {
        for line in requirements.lines() {
            python_req(&mut result, line);
        }
    }
    result.report("Python", json!({"requires_python": requirement}))
}

fn go(manifest: &str) -> Value {
    let mut result = Deps::default();
    let mut group = false;
    let (mut version, mut toolchain) = (None, None);
    for line in manifest.lines() {
        let line = line.split_once("//").map_or(line, |(before, _)| before);
        let mut fields = line.split_ascii_whitespace();
        let Some(first) = fields.next() else {
            continue;
        };
        if !group {
            match first {
                "go" => version = fields.next().and_then(exact),
                "toolchain" => {
                    toolchain = fields
                        .next()
                        .and_then(|s| s.strip_prefix("go"))
                        .and_then(exact)
                }
                "require" => {
                    if let Some(module) = fields.next() {
                        if module == "(" {
                            group = true;
                        } else {
                            go_dep(&mut result, module, fields.next());
                        }
                    }
                }
                _ => {}
            }
        } else if first == ")" {
            group = false;
        } else {
            go_dep(&mut result, first, fields.next());
        }
    }
    result.report("Go", json!({"go": version, "toolchain": toolchain}))
}

fn go_dep(result: &mut Deps, module: &str, version: Option<&str>) {
    if module.len() <= 100
        && module.split('/').all(plain_name)
        && let Some(v) = version
            .and_then(exact_semver)
            .filter(|v| v.starts_with('v'))
    {
        result.add(module, Version::Pinned(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry<'a>(v: &'a Value, name: &str) -> &'a Value {
        v["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()
    }

    #[test]
    fn cargo_only_uses_direct_lock_edges_and_disambiguates_versions() {
        let manifest = r#"
            [package]
            name = "demo"
            version = "1.0.0"
            edition = "2024"
            rust-version = "1.85"
            [dependencies]
            serde = "1"
            ui = { package = "slint", version = "1.19" }
            orphan = "0.2"
            missing = { git = "https://private.example/DO_NOT_EXPOSE" }
            [target.'cfg(windows)'.dev-dependencies.windows-sys]
            version = "0.61"
        "#;
        let lock = r#"
            version = 4
            [[package]]
            name = "demo"
            version = "1.0.0"
            dependencies = [
                "serde",
                "slint 1.19.1",
                "windows-sys",
            ]
            [[package]]
            name = "serde"
            version = "1.0.228"
            [[package]]
            name = "slint"
            version = "1.19.1"
            [[package]]
            name = "slint"
            version = "1.17.0"
            [[package]]
            name = "windows-sys"
            version = "0.61.2"
            [[package]]
            name = "orphan"
            version = "0.2.99"
        "#;
        let result = cargo(manifest, Some(lock));
        assert_eq!(result["language"]["edition"], "2024");
        assert_eq!(entry(&result, "serde")["resolved"], "1.0.228");
        assert_eq!(entry(&result, "slint")["resolved"], "1.19.1");
        assert_eq!(entry(&result, "windows-sys")["resolved"], "0.61.2");
        assert_eq!(entry(&result, "orphan")["requested"], "0.2");
        assert!(entry(&result, "orphan").get("resolved").is_none());
        assert!(!result.to_string().contains("DO_NOT_EXPOSE"));
        let ambiguous = lock.replace("slint 1.19.1", "slint");
        assert_eq!(
            entry(&cargo(manifest, Some(&ambiguous)), "slint")["requested"],
            "1.19"
        );
    }

    #[test]
    fn node_distinguishes_pins_and_ranges_without_urls_or_scripts() {
        let value = json!({
            "engines": {"node": ">=20 <23"},
            "dependencies": {"react": "19.2.0", "@example/ui": "^2.1.0", "node-wild": "1.2.x", "git-lib": "git+https://secret.example"},
            "scripts": {"build": "DO_NOT_REPORT"},
        });
        let result = node(&value);
        assert_eq!(result["language"]["node"], ">=20 <23");
        assert_eq!(entry(&result, "react")["pinned"], "19.2.0");
        assert_eq!(entry(&result, "@example/ui")["requested"], "^2.1.0");
        assert_eq!(entry(&result, "node-wild")["requested"], "1.2.x");
        assert!(entry(&result, "node-wild").get("pinned").is_none());
        assert!(!result.to_string().contains("secret.example"));
        assert!(!result.to_string().contains("DO_NOT_REPORT"));
    }

    #[test]
    fn python_keeps_pins_and_conditions_separate() {
        let manifest = r#"
            [project]
            requires-python = ">=3.11"
            dependencies = [
              "httpx==0.28.1",
              'requests[socks]>=2.0,<3; python_version > "3.11"',
            ]
            description = '''
                [project]
                dependencies = ["not-a-dependency==8.0"]
            '''
            [project.optional-dependencies]
            test = ["pytest>=8"]
        "#;
        let result = python(
            Some(manifest),
            Some("typing-extensions==4.15.0 # note\n-e git+https://secret.example\n"),
        );
        assert_eq!(result["language"]["requires_python"], ">=3.11");
        assert_eq!(entry(&result, "httpx")["pinned"], "0.28.1");
        assert_eq!(entry(&result, "requests")["requested"], ">=2.0,<3");
        assert_eq!(entry(&result, "pytest")["requested"], ">=8");
        assert_eq!(entry(&result, "typing-extensions")["pinned"], "4.15.0");
        assert!(!result.to_string().contains("not-a-dependency"));
        assert!(!result.to_string().contains("secret.example"));
    }

    #[test]
    fn go_only_reads_require_directives() {
        let result = go("module example.test/demo\ngo 1.24.1\ntoolchain go1.24.2\n\
             require github.com/acme/one v2.3.4\nrequire (\n\
             golang.org/x/text v0.21.0 // indirect\n)\n\
             replace github.com/acme/one => C:\\private\\path\n");
        assert_eq!(result["language"]["go"], "1.24.1");
        assert_eq!(result["language"]["toolchain"], "1.24.2");
        assert_eq!(entry(&result, "github.com/acme/one")["pinned"], "v2.3.4");
        assert_eq!(entry(&result, "golang.org/x/text")["pinned"], "v0.21.0");
        assert!(!result.to_string().contains("private"));
    }

    #[test]
    fn summary_bound_is_explicit() {
        let mut many = serde_json::Map::new();
        for n in 0..100 {
            many.insert(format!("pkg-{n:03}"), json!("1.0.0"));
        }
        let result = node(&json!({"dependencies": many}));
        assert_eq!(result["dependencies"].as_array().unwrap().len(), MAX_DEPS);
        assert_eq!(result["truncated"], true);
    }

    #[test]
    #[ignore = "read-only smoke against the local Bobo checkout"]
    fn live_project_deps_bobo() {
        let summary = inspect(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let summary: Value = serde_json::from_str(&summary).unwrap();
        let rust = &summary["ecosystems"][0];
        assert_eq!(rust["ecosystem"], "Rust");
        assert_eq!(rust["language"]["edition"], "2024");
        assert_eq!(entry(rust, "slint")["resolved"], "1.19.1");
    }
}
