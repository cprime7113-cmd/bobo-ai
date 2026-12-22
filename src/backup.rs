use crate::{
    Result,
    chat::{safe, sensitive},
    engine,
};
use std::{
    fs,
    io::{Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
const MARK: &str = ".bobo-backup.json";
pub fn destination(root: &Path) -> Result<PathBuf> {
    let p = root.join("perfil.json");
    if p.try_exists()? {
        let v = engine::read(&p)?;
        if let Some(s) = v["backup_dir"].as_str() {
            let d = PathBuf::from(s);
            if !d.is_absolute() {
                return Err("Destino de backup inválido".into());
            }
            return Ok(d);
        }
    }
    Ok(root.join("backups/projetos"))
}
fn plain(p: &Path) -> Result<bool> {
    Ok(p.symlink_metadata()?.file_attributes() & 0x400 == 0)
}
fn check(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        return Err("Backup cancelado".into());
    }
    Ok(())
}
fn copy_tree(src: &Path, dst: &Path, stop: &AtomicBool) -> Result<[usize; 3]> {
    let mut buf = vec![0u8; 65536];
    let mut pending = vec![PathBuf::new()];
    let mut stats = [0; 3];
    while let Some(rel) = pending.pop() {
        for entry in fs::read_dir(safe(src, rel.to_str().ok_or("Nome inválido")?)?)? {
            check(stop)?;
            let entry = entry?;
            let sub = rel.join(entry.file_name());
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if sensitive(&sub) {
                stats[1] += 1;
                continue;
            }
            if !plain(&entry.path())?
                || matches!(
                    name.as_str(),
                    ".git"
                        | "target"
                        | "node_modules"
                        | "dist"
                        | "build"
                        | ".venv"
                        | "__pycache__"
                        | MARK
                )
            {
                stats[2] += 1;
                continue;
            }
            let key = sub.to_str().ok_or("Nome inválido")?;
            let from = safe(src, key)?;
            let to = safe(dst, key)?;
            if entry.file_type()?.is_dir() {
                fs::create_dir(to)?;
                pending.push(sub)
            } else if entry.file_type()?.is_file() {
                let mut input = match crate::windows::regular(&from) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                        stats[2] += 1;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let mut output = fs::File::create_new(to)?;
                let before = input.metadata()?;
                let mut copied = 0u64;
                loop {
                    check(stop)?;
                    let n = input.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    copied += n as u64;
                    if copied > before.len() {
                        return Err(format!("Arquivo mudou durante o backup: {key}").into());
                    }
                    output.write_all(&buf[..n])?
                }
                let after = input.metadata()?;
                if copied != before.len()
                    || copied != after.len()
                    || before.modified()? != after.modified()?
                {
                    return Err(format!("Arquivo mudou durante o backup: {key}").into());
                }
                output.sync_all()?;
                stats[0] += 1
            }
        }
    }
    Ok(stats)
}
fn owned(dir: &Path, p: &Path, src: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if p.parent() != Some(dir)
        || src.starts_with(p)
        || !plain(p).unwrap_or(false)
        || p.canonicalize().ok().as_deref() != Some(p)
        || !p.is_dir()
    {
        return false;
    }
    let Ok(f) = crate::windows::regular(&p.join(MARK)) else {
        return false;
    };
    f.metadata().is_ok_and(|m| m.len() < 65536)
        && serde_json::from_reader::<_, serde_json::Value>(f.take(65536))
            .is_ok_and(|v| v == serde_json::json!({"bobo":1,"source":src,"snapshot":name}))
}
fn retain(dir: &Path, prefix: &str, src: &Path, current: &Path) -> Result<()> {
    let mut old = vec![];
    for e in fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(date) = name.strip_prefix(prefix) else {
            continue;
        };
        if date.len() != 15
            || !date.bytes().enumerate().all(|(i, b)| {
                if i == 8 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
            || !e.file_type()?.is_dir()
            || !plain(&p)?
            || p == current
        {
            continue;
        }
        if owned(dir, &p, src) {
            old.push(p)
        }
    }
    old.sort();
    for p in old.iter().rev().skip(9) {
        if owned(dir, p, src) && plain(dir)? && dir.canonicalize()? == dir {
            fs::remove_dir_all(p)?
        }
    }
    Ok(())
}
pub fn snapshot(src: &Path, dir: &Path, stop: &AtomicBool) -> Result<String> {
    check(stop)?;
    if !plain(src)? || !src.is_dir() || !dir.is_absolute() {
        return Err("Pasta inválida ou link".into());
    }
    let src = src.canonicalize()?;
    let prefix = format!(
        "{}_",
        src.file_name()
            .and_then(|s| s.to_str())
            .ok_or("Selecione um projeto, não a unidade inteira")?
    );
    for parent in dir.ancestors() {
        if parent.try_exists()?
            && (!plain(parent)?
                || parent.canonicalize()?.to_string_lossy().to_lowercase()
                    == src.to_string_lossy().to_lowercase())
        {
            return Err("Escolha um destino fora do projeto e sem links".into());
        }
    }
    fs::create_dir_all(dir)?;
    let base = dir.canonicalize()?;
    if Path::new(&base.to_string_lossy().to_lowercase())
        .starts_with(src.to_string_lossy().to_lowercase())
    {
        return Err("Destino dentro do projeto".into());
    }
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    let name = format!(
        "{prefix}{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let dst = safe(&base, &name)?;
    if let Err(e) = fs::create_dir(&dst) {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(
                "Já existe um backup com este horário. Aguarde um segundo e tente novamente."
                    .into(),
            );
        }
        return Err(e.into());
    }
    let result = (|| -> Result<_> {
        let stats = copy_tree(&src, &dst, stop)?;
        check(stop)?;
        let mut marker = fs::File::create_new(safe(&dst, MARK)?)?;
        marker.write_all(&serde_json::to_vec(
            &serde_json::json!({"bobo":1,"source":src,"snapshot":name}),
        )?)?;
        marker.sync_all()?;
        Ok(stats)
    })();
    let [copied, secret, skip] = result.inspect_err(|_| {
        if plain(&dst).unwrap_or(false)
            && dst.parent() == Some(base.as_path())
            && dst.canonicalize().as_deref().ok() == Some(dst.as_path())
        {
            let _ = fs::remove_dir_all(&dst);
        }
    })?;
    let warn = retain(&base, &prefix, &src, &dst)
        .err()
        .map(|e| format!(" · retenção incompleta {e}"))
        .unwrap_or_default();
    Ok(format!(
        "{} · {copied} arquivos · {secret} sensíveis e {skip} itens ignorados{warn}",
        dir.join(name).display()
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_rules() {
        let tmp = std::env::temp_dir().join(format!("gume-bak-{}", crate::stamp()));
        let src = tmp.join("proj");
        let dst = tmp.join("dest");
        fs::create_dir_all(src.join("target")).unwrap();
        for name in [
            ".env",
            ".env.test",
            "a.PEM",
            "b.key",
            "ID_RSA.pub",
            "credentials.json",
            "secrets.txt",
            "target/x",
            "ok.rs",
        ] {
            fs::write(src.join(name), "a").unwrap()
        }
        fs::hard_link(src.join(".env"), src.join("alias.txt")).unwrap();
        let stop = AtomicBool::new(false);
        assert!(snapshot(&src, &src.join("sub"), &stop).is_err());
        assert!(snapshot(&src, &dst, &stop).unwrap().contains("7 sensíveis"));
        let p = fs::read_dir(&dst).unwrap().next().unwrap().unwrap().path();
        assert!(p.join("ok.rs").exists());
        assert_eq!(fs::read_dir(&p).unwrap().count(), 2);
        let src = src.canonicalize().unwrap();
        let dst = dst.canonicalize().unwrap();
        for i in 0..12 {
            let name = format!("proj_20240101-{i:06}");
            let d = dst.join(&name);
            fs::create_dir(&d).unwrap();
            if i > 0 {
                fs::write(
                    d.join(MARK),
                    serde_json::json!({"bobo":1,"source":src,"snapshot":name}).to_string(),
                )
                .unwrap()
            }
        }
        let current = p.canonicalize().unwrap();
        assert!(owned(&dst, &current, &src));
        assert!(!owned(&src, &current, &src));
        assert!(!owned(&dst, &current, &dst));
        let fake = dst.join("proj_20240101-000000");
        fs::write(fake.join(MARK), b"{}").unwrap();
        assert!(!owned(&dst, &fake, &src));
        // Never prune a parent of the project, even with a matching marker.
        let inner = fake.join("proj");
        fs::write(
            fake.join(MARK),
            serde_json::json!({"bobo":1,"source":inner,"snapshot":"proj_20240101-000000"})
                .to_string(),
        )
        .unwrap();
        assert!(!owned(&dst, &fake, &inner));
        retain(&dst, "proj_", &src, &p.canonicalize().unwrap()).unwrap();
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 11);
        assert!(dst.join("proj_20240101-000000").exists());
        fs::remove_dir_all(tmp).unwrap()
    }
}
