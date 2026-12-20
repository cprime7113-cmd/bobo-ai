//! Best-effort document cache. Only validated, owned entries are evicted.
use crate::{Result, chat::safe, engine, windows::regular};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, sync::Mutex};
const LIMIT: u64 = 32 * 1024 * 1024;
const COUNT: usize = 100;
static LOCK: Mutex<()> = Mutex::new(());
thread_local! {
    static READ_ONLY_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[must_use]
pub(crate) struct ReadOnlyGuard(std::marker::PhantomData<std::rc::Rc<()>>);

pub(crate) fn read_only_guard() -> ReadOnlyGuard {
    READ_ONLY_DEPTH.with(|depth| depth.set(depth.get().checked_add(1).expect("cache guard depth")));
    ReadOnlyGuard(std::marker::PhantomData)
}
impl Drop for ReadOnlyGuard {
    fn drop(&mut self) {
        let _ = READ_ONLY_DEPTH.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))
}
fn key(url: &str) -> String {
    format!("{}.json", hash(url))
}
fn ttl(url: &str) -> u64 {
    if let Ok(u) = ureq::get(url).request_url() {
        let u = u.as_url();
        if matches!(
            u.host_str(),
            Some(
                "docs.rs"
                    | "doc.rust-lang.org"
                    | "developer.mozilla.org"
                    | "learn.microsoft.com"
                    | "docs.python.org"
            )
        ) || u
            .path()
            .split('/')
            .any(|x| matches!(x, "docs" | "reference" | "documentation"))
        {
            return 604800;
        }
    }
    86400
}
fn read(path: &Path) -> Option<(Value, u64)> {
    let file = regular(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > LIMIT {
        return None;
    }
    let mut buf = Vec::new();
    file.take(size + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 != size {
        return None;
    }
    let v: Value = serde_json::from_slice(&buf).ok()?;
    let url = v["url"].as_str()?;
    let text = v["content"].as_str()?;
    if path.file_name()?.to_str()? != key(url)
        || v["bytes"] != text.len()
        || text.trim().is_empty()
        || v["content_sha256"] != hash(text)
        || v["ttl_secs"] != ttl(url)
    {
        return None;
    }
    v["fetched_at"].as_u64()?;
    Some((v, size))
}
pub fn get(root: &Path, url: &str, now: u64) -> Option<(String, String)> {
    let _guard = LOCK.lock().ok()?;
    let path = safe(root, &format!("cache/web/{}", key(url))).ok()?;
    let (v, _) = read(&path)?;
    if v["url"] != url || now.checked_sub(v["fetched_at"].as_u64()?)? >= ttl(url) {
        return None;
    }
    Some((
        v["content"].as_str()?.into(),
        v["date_utc"].as_str()?.into(),
    ))
}
pub fn put(root: &Path, url: &str, text: &str, now: u64) -> Result<()> {
    if READ_ONLY_DEPTH.with(|depth| depth.get() != 0) {
        return Ok(());
    }
    let _guard = LOCK.lock().map_err(|_| "Cache indisponível")?;
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTime(&mut t) };
    let date = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let data = serde_json::to_vec(
        &json!({"url":url,"content":text,"bytes":text.len(),"content_sha256":hash(text),"fetched_at":now,"date_utc":date,"ttl_secs":ttl(url)}),
    )?;
    if data.len() as u64 > LIMIT || text.trim().is_empty() {
        return Ok(());
    }
    let dir = safe(root, "cache/web")?;
    fs::create_dir_all(&dir)?;
    let path = safe(root, &format!("cache/web/{}", key(url)))?;
    let mut owned = vec![];
    let mut size = data.len() as u64;
    let mut count = 1;
    for item in fs::read_dir(&dir)? {
        let p = item?.path();
        if p == path {
            regular(&p)?;
            continue;
        }
        let meta = p.symlink_metadata()?;
        size = size.saturating_add(meta.len());
        count += 1;
        if p.extension().is_some_and(|x| x == "json")
            && p.file_stem().is_some_and(|x| x.len() == 64)
            && let Some((v, n)) = read(&p)
        {
            owned.push((v["fetched_at"].as_u64().unwrap(), p, n));
        }
    }
    owned.sort_unstable();
    for (_, p, n) in owned {
        if count <= COUNT && size <= LIMIT {
            break;
        }
        regular(&p)?;
        fs::remove_file(p)?;
        size = size.saturating_sub(n);
        count -= 1;
    }
    if count > COUNT || size > LIMIT {
        return Err("Cache cheio".into());
    }
    engine::atomic_checked(&path, &data, || {
        if safe(root, &format!("cache/web/{}", key(url)))? != path {
            return Err("Destino alterado".into());
        }
        if path.try_exists()? {
            regular(&path)?;
        }
        Ok(())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_read_only_never_creates_or_mutates_disk_cache() -> Result<()> {
        let root = std::env::temp_dir().join(format!("cache-ro-{}", crate::stamp()));
        fs::create_dir(&root)?;
        let cached = "https://example.org/existing";
        let unseen = "https://example.org/new";
        put(&root, cached, "existing", 10)?;
        {
            let _outer = read_only_guard();
            {
                let _nested = read_only_guard();
                put(&root, unseen, "not written", 11)?;
            }
            assert_eq!(get(&root, cached, 11).unwrap().0, "existing");
            put(&root, cached, "not overwritten", 11)?;
            assert!(get(&root, unseen, 11).is_none());
            assert_eq!(get(&root, cached, 11).unwrap().0, "existing");
        }
        put(&root, unseen, "enabled again", 12)?;
        assert_eq!(get(&root, unseen, 12).unwrap().0, "enabled again");
        fs::remove_dir_all(&root)?;
        Ok(())
    }
    #[test]
    fn expiry_integrity_and_eviction() -> Result<()> {
        let root = std::env::temp_dir().join(format!("cache-{}", crate::stamp()));
        fs::create_dir(&root)?;
        let url = "https://docs.rs/example";
        put(&root, url, "Código", 10)?;
        assert_eq!(get(&root, url, 11).unwrap().0, "Código");
        assert!(get(&root, url, 604810).is_none());
        assert_eq!(ttl("https://example.org/"), 86400);
        let dir = root.join("cache/web");
        let link = dir.join(key("https://example.org/link"));
        let other = root.join("other");
        fs::write(&other, "original")?;
        fs::hard_link(&other, &link)?;
        assert!(put(&root, "https://example.org/link", "overwrite", 12).is_err());
        for i in 0..100 {
            put(&root, &format!("https://example.org/{i}"), "test", 20 + i)?
        }
        assert_eq!(fs::read_dir(&dir)?.count(), 100);
        assert!(get(&root, url, 120).is_none());
        assert_eq!(fs::read_to_string(&other)?, "original");
        let latest = "https://example.org/99";
        let p = dir.join(key(latest));
        fs::write(&p, fs::read_to_string(&p)?.replace("test", "edit"))?;
        assert!(get(&root, latest, 121).is_none());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
