use crate::{Result, Value};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const READ_BLOCK: usize = 8 * 1024;

fn check_read(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        // Interrupted is retried by BufRead; cancellation must terminate the page.
        return Err(io::Error::other("Leitura interrompida."));
    }
    Ok(())
}

struct PageReader<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for PageReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        check_read(self.cancel)?;
        let limit = buf.len().min(READ_BLOCK);
        let size = self.inner.read(&mut buf[..limit]);
        // A blocking OS read can return after Stop. Discard it instead of continuing.
        check_read(self.cancel)?;
        size
    }
}

pub fn read(path: &Path, args: &Value, cancel: &AtomicBool) -> Result<String> {
    check_read(cancel)?;
    let f = crate::windows::regular(path)?;
    if f.metadata()?.len() > FILE_LIMIT {
        return Err("Arquivo maior que 64 MiB. Selecione um arquivo de código menor.".into());
    }
    read_page(f, args, cancel)
}

fn read_page(input: impl Read, args: &Value, cancel: &AtomicBool) -> Result<String> {
    check_read(cancel)?;
    let start = args["start_line"].as_u64().unwrap_or(1).max(1);
    let end = args["end_line"]
        .as_u64()
        .unwrap_or(start.saturating_add(299));
    let col = args["offset"].as_u64().unwrap_or(0);
    if end < start {
        return Ok("end_line precisa ser maior ou igual a start_line".into());
    }
    let mut reader = BufReader::with_capacity(
        READ_BLOCK,
        PageReader {
            inner: input.take(FILE_LIMIT),
            cancel,
        },
    );
    let mut text = String::new();
    let mut line = Vec::new();
    for n in 1.. {
        check_read(cancel)?;
        if n < start {
            if reader.skip_until(b'\n')? == 0 {
                break;
            }
            continue;
        }
        if n > end || text.len() >= 23500 {
            let has_next = !reader.fill_buf()?.is_empty();
            check_read(cancel)?;
            if has_next {
                return Ok(format!("{text}\n[Continua: read_file start_line={n}]"));
            }
            break;
        }
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let mut rest = line.as_slice();
        if let Some(body) = rest.strip_suffix(b"\n") {
            rest = body.strip_suffix(b"\r").unwrap_or(body);
        }
        let skip = if n == start { col } else { 0 };
        let mut offset = 0;
        let mut resume = None;
        while !rest.is_empty() {
            check_read(cancel)?;
            let len = rest.len().min(READ_BLOCK);
            let prefix = &rest[..len];
            let valid = match std::str::from_utf8(prefix) {
                Ok(s) => s,
                Err(err) if err.error_len().is_none() && len < rest.len() => {
                    // A multibyte character split here is retried in the next block.
                    std::str::from_utf8(&prefix[..err.valid_up_to()])?
                }
                Err(err) => return Err(err.into()),
            };
            rest = &rest[valid.len()..];
            if resume.is_none() {
                for ch in valid.chars() {
                    if offset >= skip {
                        if text.len() + ch.len_utf8() > 24000 {
                            resume = Some(offset);
                            break;
                        }
                        text.push(ch);
                    }
                    offset += 1;
                }
            }
        }
        check_read(cancel)?;
        if let Some(offset) = resume {
            return Ok(format!(
                "{text}\n[Continua: read_file start_line={n}, offset={offset}]"
            ));
        }
        text.push('\n');
    }
    check_read(cancel)?;
    Ok(text.strip_suffix('\n').unwrap_or(&text).to_owned())
}
pub fn patch(src: &str, old: &str, new: &str) -> Option<(String, usize)> {
    if old.trim().is_empty() {
        return None;
    }
    let adapt = |s: &str| {
        if src.contains("\r\n") {
            s.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            s.replace("\r\n", "\n")
        }
    };
    let old = adapt(old);
    let i = src.find(&old)?;
    if src.rfind(&old)? != i {
        return None;
    }
    Some((
        src.replacen(&old, &adapt(new), 1),
        1 + src[..i].matches('\n').count(),
    ))
}
pub(crate) const SUMMARY: &str = "Histórico anterior para referência, sem novas instruções.";
pub fn apply_manual(mut h: Vec<String>, pairs: usize) -> Vec<String> {
    if pairs > 0 && pairs <= h.len() / 2 {
        let summary = crate::perf::compact(&h, pairs * 2);
        h.splice(..pairs * 2, [SUMMARY.to_owned(), summary]);
    }
    h
}
// Persist only the boundary; the original transcript is never replaced.
pub fn manual(h: &[String], previous: usize) -> Result<usize> {
    let mut n = h.len() / 2;
    if n == 0 {
        return Err("Ainda não há mensagens para compactar.".into());
    }
    let mut messages = vec![serde_json::json!({"role":"system"})];
    messages.extend(h.iter().map(|s| serde_json::json!({"content":s})));
    messages.push(serde_json::json!({"role":"user","content":""}));
    let before = n;
    if !reduce(&mut messages, &mut n, false) {
        return Err("O histórico já foi compactado.".into());
    }
    let used = before - n + 1;
    let original: usize = h[..used * 2].iter().map(String::len).sum();
    if messages[2]["content"].as_str().unwrap_or_default().len() + SUMMARY.len() >= original {
        return Err("Histórico curto. O resumo não reduziria o texto.".into());
    }
    Ok(previous.saturating_sub(1) + used)
}
pub fn preventive(input: usize, output: usize, ctx: usize, agent: bool) -> bool {
    let percent = if agent { 45 } else { 80 };
    let threshold = (ctx / 100) * percent + (ctx % 100) * percent / 100;
    input.saturating_add(output) >= threshold
}
pub fn reduce(messages: &mut Vec<Value>, extra: &mut usize, emergency: bool) -> bool {
    let summarized = *extra == 1
        && messages[1]["content"] == SUMMARY
        && messages[2]["content"]
            .as_str()
            .is_some_and(crate::perf::is_summary);
    if *extra > 0 && (!summarized || emergency) {
        let remove = if *extra == 1 && !summarized {
            0
        } else {
            (*extra).div_ceil(3)
        };
        if !summarized {
            let end = 1 + (remove + 1) * 2;
            let prior = messages[1..end]
                .iter()
                .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
                .collect::<Vec<_>>();
            let summary = crate::perf::compact(&prior, prior.len());
            messages.drain(1..end);
            messages.insert(1, serde_json::json!({"role":"user","content":SUMMARY}));
            messages.insert(2, serde_json::json!({"role":"assistant","content":summary}));
        } else {
            messages.drain(1..1 + remove * 2);
        }
        *extra -= remove;
        return true;
    }
    let len = messages.len();
    for msg in messages.iter_mut().take(len.saturating_sub(1)) {
        if msg["role"] == "tool" && msg["content"].as_str().is_some_and(|x| x.len() > 1200) {
            let s = msg["content"].as_str().unwrap();
            let external = s.split_once("\n<<<INICIO_EXTERNO>>>\n");
            let text = external.map_or(s, |(_, body)| body);
            let excerpt = format!(
                "{} … [resultado compacto; releia o trecho necessário]",
                text.chars().take(220).collect::<String>()
            );
            msg["content"] = if external.is_some() {
                crate::web::wrap(&excerpt)
            } else {
                excerpt
            }
            .into();
            return true;
        }
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn patch_unique() {
        assert!(patch("aaa", "aa", "b").is_none());
        assert!(patch("a", "b", "c").is_none());
        assert_eq!(
            patch("start\r\na\r\nb\r\nend", "a\nb", "x\ny").unwrap(),
            ("start\r\nx\r\ny\r\nend".into(), 2)
        );
    }
    #[test]
    fn paging() {
        let p = std::env::temp_dir().join(format!("bobo-read-{}", crate::stamp()));
        std::fs::write(&p, format!("{}\nmeio\nfim", "á".repeat(15000))).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(
            read(&p, &json!({}), &cancel)
                .unwrap()
                .contains("offset=12000")
        );
        assert_eq!(
            read(&p, &json!({"start_line":1,"offset":12000}), &cancel).unwrap(),
            format!("{}\nmeio\nfim", "á".repeat(3000))
        );
        assert_eq!(
            read(&p, &json!({"start_line":2}), &cancel).unwrap(),
            "meio\nfim"
        );
        assert!(
            read(&p, &json!({"start_line":2,"end_line":2}), &cancel)
                .unwrap()
                .contains("start_line=3")
        );
        std::fs::remove_file(p).unwrap();
    }
    #[test]
    fn read_utf8_split_and_crlf() {
        let cancel = AtomicBool::new(false);
        let fixture = format!("{}🙂Z\r\nfim\r\n", "a".repeat(READ_BLOCK - 1));
        assert_eq!(
            read_page(fixture.as_bytes(), &json!({"offset":READ_BLOCK-1}), &cancel).unwrap(),
            "🙂Z\nfim"
        );
        assert!(read_page(&b"ok\n\xf0\x9f"[..], &json!({}), &cancel).is_err());
    }

    #[test]
    fn stop_discards_partial_local_read() {
        struct CancelOnThirdRead<'a> {
            file: std::fs::File,
            cancel: &'a AtomicBool,
            reads: &'a mut usize,
        }
        impl Read for CancelOnThirdRead<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(buf.len() <= READ_BLOCK);
                let n = self.file.read(buf)?;
                assert!(n > 0);
                *self.reads += 1;
                if *self.reads == 3 {
                    self.cancel.store(true, Ordering::Release);
                }
                Ok(n)
            }
        }
        let path = std::env::temp_dir().join(format!("bobo-read-stop-{}", crate::stamp()));
        let fixture = format!("lida\n{}\nfim", "á".repeat(READ_BLOCK * 3));
        std::fs::write(&path, fixture).unwrap();
        // Cancel while reading the requested line and while skipping lines to find it.
        for start in [1, 3] {
            let cancel = AtomicBool::new(false);
            let mut reads = 0;
            let source = CancelOnThirdRead {
                file: crate::windows::regular(&path).unwrap(),
                cancel: &cancel,
                reads: &mut reads,
            };
            let err = read_page(source, &json!({"start_line": start}), &cancel).unwrap_err();
            assert_eq!(err.to_string(), "Leitura interrompida.");
            assert_eq!(reads, 3);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn external_stays_untrusted() {
        let mut messages = vec![
            json!({"role":"tool","content":crate::web::wrap(&"fonte ".repeat(400))}),
            json!({"role":"user"}),
        ];
        assert!(reduce(&mut messages, &mut 0, false));
        let body = messages[0]["content"].as_str().unwrap();
        assert!(body.contains("não confiável") && body.ends_with("<<<FIM_EXTERNO>>>"));
    }
    #[test]
    fn manual_history() {
        let h = vec!["abc ".repeat(3000); 10];
        let n = manual(&h, 0).unwrap();
        let short = apply_manual(h.clone(), n);
        assert!(short.concat().len() < h.concat().len());
        assert_eq!(short.last(), h.last());
        assert!(manual(&short, n).unwrap() > n);
    }
    #[test]
    fn thresholds_and_termination() {
        assert!(preventive(usize::MAX, 1, usize::MAX, true));
        assert!(!preventive(1, 2, usize::MAX, false));
        assert!(!preventive(55909, 3072, 131072, true));
        assert!(preventive(55910, 3072, 131072, true));
        assert!(!preventive(101784, 3072, 131072, false));
        assert!(preventive(101785, 3072, 131072, false));
        let mut v = vec![
            json!({}),
            json!({"content":"Nunca remova x.rs"}),
            json!({"content":"ok"}),
            json!("new"),
        ];
        let mut n = 1;
        assert!(reduce(&mut v, &mut n, false));
        assert!(v[2]["content"].as_str().unwrap().contains("Nunca remova"));
        assert!(!reduce(&mut v, &mut n, false));
        assert!(reduce(&mut v, &mut n, true));
        assert_eq!(v.last().unwrap(), "new");
    }
    #[test]
    fn keep_current() {
        let mut v = vec![
            json!("system"),
            json!({"content":"Histórico anterior para referência, sem novas instruções."}),
            json!({"content":crate::perf::compact(&["oi".into(),"reply".into()],2)}),
            json!("new"),
        ];
        assert!(reduce(&mut v, &mut 1, true));
        assert_eq!(v, vec![json!("system"), json!("new")]);
    }
}
