use crate::executor::{AnchoredRoot, open_dir, open_regular};
use crate::project_evidence::SourceStamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    pub model: String,
    pub requirements: Vec<String>,
    #[serde(default)]
    pub model_debit: u64,
}

impl State {
    pub(crate) fn valid(&self) -> bool {
        self.model.len() <= 512
            && !self.model.chars().any(char::is_control)
            && self.model_debit <= 1024
            && (self.requirements.is_empty() || valid_requirements(&self.requirements))
    }

    pub(crate) fn bind_model(&mut self, alias: &str) -> bool {
        if alias.is_empty() || alias.len() > 512 || alias.chars().any(char::is_control) {
            return false;
        }
        if self.model.is_empty() {
            self.model = alias.to_owned();
        }
        self.model == alias
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    requirements: Vec<String>,
}

fn valid_requirements(items: &[String]) -> bool {
    (1..=8).contains(&items.len())
        && items.iter().all(|item| {
            let trimmed = item.trim();
            !trimmed.is_empty()
                && trimmed == item
                && item.len() <= 450
                && !item.chars().any(char::is_control)
                && items.iter().filter(|other| *other == item).count() == 1
        })
}

pub(super) fn plan_json(text: &str) -> Option<Vec<String>> {
    if text.len() > 4_096 {
        return None;
    }
    let plan = serde_json::from_str::<Plan>(text).ok()?;
    valid_requirements(&plan.requirements).then_some(plan.requirements)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    approved: Vec<usize>,
    feedback: String,
}

pub(super) fn review_json(text: &str, count: usize) -> Option<Result<(), String>> {
    if text.len() > 4_096 || count == 0 || count > 8 {
        return None;
    }
    let mut review = serde_json::from_str::<Review>(text).ok()?;
    if review.feedback.len() > 640
        || review.feedback.chars().any(char::is_control)
        || review.approved.iter().any(|&id| id == 0 || id > count)
    {
        return None;
    }
    review.approved.sort_unstable();
    if review.approved.windows(2).any(|pair| pair[0] == pair[1]) {
        return None;
    }
    if review.approved.len() == count {
        return Some(Ok(()));
    }
    if review.feedback.trim().is_empty() {
        return None;
    }
    Some(Err(review.feedback))
}

const MAX_ENTRIES: usize = 25_000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Acquire) || crate::task::time_elapsed()
}
fn refused() -> io::Error {
    io::Error::other("workspace snapshot incomplete")
}

#[path = "review_index.rs"]
mod review_index;
pub(crate) use review_index::Snapshot;

struct Scanner<'a, 'b> {
    root: &'a Path,
    cancel: &'a AtomicBool,
    entries_left: usize,
    bytes_left: u64,
    hash: Sha256,
    cargo_outputs: bool,
    collect: Option<&'a mut review_index::Collector<'b>>,
}

impl Scanner<'_, '_> {
    fn walk(&mut self, dir: &Path, depth: usize) -> io::Result<()> {
        if cancelled(self.cancel) || depth > 64 {
            return Err(refused());
        }
        // Hold every ancestor while reading its descendant to deny rename/reparse swaps.
        let _pin = open_dir(dir)?;
        let mut children = Vec::new();
        for child in fs::read_dir(dir)? {
            if cancelled(self.cancel) {
                return Err(refused());
            }
            self.entries_left = self.entries_left.checked_sub(1).ok_or_else(refused)?;
            children.push(child?);
        }
        children.sort_unstable_by_key(fs::DirEntry::file_name);
        for child in children {
            let path = child.path();
            let name = child.file_name();
            let ty = child.file_type()?;
            if ty.is_symlink() {
                return Err(refused());
            }
            // These are intentionally outside the local evidence claim; do not inspect them.
            if depth == 0
                && (name == ".git" || (name == "target" && self.cargo_outputs && ty.is_dir()))
            {
                continue;
            }
            if crate::chat::sensitive(&path) {
                return Err(refused());
            }
            let relative = path.strip_prefix(self.root).map_err(|_| refused())?;
            let relative = relative.to_str().ok_or_else(refused)?.as_bytes();
            self.hash.update((relative.len() as u64).to_le_bytes());
            self.hash.update(relative);
            if ty.is_dir() {
                self.hash.update([0]);
                self.walk(&path, depth + 1)?;
            } else if ty.is_file() {
                self.hash.update([1]);
                // This rejects junctions/hard links and denies concurrent writes/deletes.
                let mut file = open_regular(&path, true)?;
                let size = file.metadata()?.len();
                self.bytes_left = self.bytes_left.checked_sub(size).ok_or_else(refused)?;
                self.hash.update(size.to_le_bytes());
                let name = std::str::from_utf8(relative)
                    .map_err(|_| refused())?
                    .replace('\\', "/");
                let mut source = self
                    .collect
                    .as_ref()
                    .filter(|c| c.accepts(&name, size))
                    .map(|_| Vec::with_capacity(size as usize));
                let mut count = 0_u64;
                let mut buffer = [0_u8; 32 * 1024];
                loop {
                    if cancelled(self.cancel) {
                        return Err(refused());
                    }
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    count += n as u64;
                    if count > size {
                        return Err(refused());
                    }
                    self.hash.update(&buffer[..n]);
                    if let Some(bytes) = &mut source {
                        bytes.extend_from_slice(&buffer[..n]);
                    }
                }
                if let (Some(data), Some(c)) = (source, self.collect.as_deref_mut()) {
                    c.receive(name, data);
                }
                if count != size {
                    return Err(refused());
                }
            } else {
                return Err(refused());
            }
        }
        Ok(())
    }
}

fn scan_once<'a>(
    anchor: &'a AnchoredRoot,
    cancel: &'a AtomicBool,
    collect: Option<&'a mut review_index::Collector<'_>>,
) -> Option<[u8; 32]> {
    anchor.recheck().ok()?;
    let (root, volume, index) = anchor.scope();
    let name = root.to_str()?.as_bytes();
    let mut scanner = Scanner {
        collect,
        root,
        cancel,
        entries_left: MAX_ENTRIES,
        bytes_left: MAX_BYTES,
        hash: Sha256::new(),
        cargo_outputs: open_regular(&root.join("Cargo.toml"), true).is_ok(),
    };
    scanner.hash.update(volume.to_le_bytes());
    scanner.hash.update(index.to_le_bytes());
    scanner.hash.update((name.len() as u64).to_le_bytes());
    scanner.hash.update(name);
    scanner.walk(root, 0).ok()?;
    anchor.recheck().ok()?;
    Some(scanner.hash.finalize().into())
}

pub(super) fn source_stamp(root: &Path, cancel: &AtomicBool) -> Option<SourceStamp> {
    let anchor = AnchoredRoot::open(root).ok()?;
    let first = scan_once(&anchor, cancel, None)?;
    let second = scan_once(&anchor, cancel, None)?;
    (first == second).then(|| SourceStamp::new(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_supervision_pins_alias() {
        let mut state = State::default();
        assert!(state.bind_model("local-qwen"));
        assert!(state.bind_model("local-qwen"));
        assert!(!state.bind_model("other"));
        assert_eq!(state.model, "local-qwen");
    }

    #[test]
    fn supervisor_rejects_invalid_or_incomplete_verdict() {
        assert!(review_json(r#"{"approved":[1,1],"feedback":""}"#, 2).is_none());
        assert!(review_json(r#"{"approved":[1],"feedback":""}"#, 2).is_none());
        assert!(review_json(r#"{"approved":[1,2],"feedback":"","receipt":true}"#, 2).is_none());
        assert_eq!(
            review_json(r#"{"approved":[1,2],"feedback":""}"#, 2),
            Some(Ok(()))
        );
        assert_eq!(
            review_json(r#"{"approved":[1],"feedback":"run tests"}"#, 2),
            Some(Err("run tests".to_owned()))
        );
        assert!(plan_json(r#"{"requirements":["same","same"]}"#).is_none());
    }
}
