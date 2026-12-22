use crate::{Result, history};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

pub fn summary(text: &str, blocks: &[history::MessageBlock]) -> String {
    let count = blocks.iter().filter(|b| b.code).count();
    let truncated = text.contains("[Resposta cortada pelo limite");
    let fenced = text
        .lines()
        .any(|s| s.trim_start().starts_with("~~~") || s.trim_start().starts_with("```"));
    let raw = text.trim_start().to_ascii_lowercase();
    let html = raw.starts_with("<!doctype html") || raw.starts_with("<html");
    if count == 0 && !fenced && !html {
        return String::new();
    }
    if truncated {
        return "Resposta incompleta · solicite uma versão menor antes de executar.".into();
    }
    let mut tags = Vec::new();
    for b in blocks.iter().filter(|b| b.code && !b.language.is_empty()) {
        let tag = b.language.to_uppercase();
        if !tags.contains(&tag) && tags.len() < 4 {
            tags.push(tag);
        }
    }
    if html && tags.is_empty() {
        tags.push("HTML".into());
    }
    let title = match count {
        0 => "Código na resposta".to_string(),
        1 => "1 bloco de código".into(),
        n => format!("{n} blocos de código"),
    };
    let detail = if tags.is_empty() {
        title
    } else {
        format!("{title} · {}", tags.join(" / "))
    };
    if html || count == 0 {
        return detail;
    }
    // Keep the model's prose separate from application evidence. In particular
    // never use an instruction to run a command as the summary of a delivery.
    if blocks.iter().filter(|b| !b.code).any(|b| {
        let prose = b.text.to_lowercase();
        prose.contains("somente leitura") && prose.contains("não posso criar arquivos")
    }) {
        return format!("O modelo informou acesso somente leitura. Criação dos arquivos sem confirmação nesta resposta.\n{detail}");
    }
    let mut lines = Vec::new();
    for block in blocks.iter().filter(|b| !b.code) {
        for raw in block.text.lines() {
            let line = raw.trim_matches(['#', ' ', '*', '\r']);
            if line.starts_with("~~~") || line.starts_with("```") {
                break;
            }
            if matches!(line.trim_end_matches(':').to_lowercase().as_str(),
                "o que foi feito" | "o que falta" | "plano passo a passo" | "próximos passos")
                || line.len() < 10
                || line.ends_with(':')
                || line.contains(['<', '>', '{', '}', ';', '~', '`'])
                || line.starts_with(['$', '|'])
                || line.contains("://")
                || line.starts_with("Para criar agora")
                || line.starts_with("Estrutura do projeto")
            {
                continue;
            }
            let mut chars = line.chars();
            let mut short = chars.by_ref().take(174).collect::<String>();
            if chars.next().is_some() {
                short.push('…');
            }
            if !lines.contains(&short) {
                lines.push(short);
            }
            if lines.len() == 2 {
                break;
            }
        }
        if lines.len() == 2 {
            break;
        }
    }
    if lines.is_empty() {
        return detail;
    }
    format!("{}\n{detail}", lines.join(" "))
}
pub fn html(text: &str) -> Option<String> {
    if text.len() > 2_000_000 || text.contains("[Resposta cortada pelo limite") {
        return None;
    }
    let blocks = history::blocks(text);
    let mut parts = blocks.iter().filter(|b| b.code);
    let page = if let Some(first) = parts.next() {
        if !matches!(
            first.language.to_ascii_lowercase().as_str(),
            "html" | "htm" | ""
        ) || parts.next().is_some()
        {
            return None;
        }
        first.text.trim()
    } else {
        text.trim()
    };
    let raw = page.to_ascii_lowercase();
    if !(raw.starts_with("<!doctype html") || raw.starts_with("<html"))
        || !raw.ends_with("</html>")
        || raw.contains("<link ")
        || raw.contains("<script src")
        || raw.contains("<base ")
    {
        return None;
    }
    Some(page.into())
}
pub struct Site {
    port: u16,
    expected: Arc<String>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Site {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
    pub fn start(page: String) -> Result<Self> {
        if page.len() > 2_000_000 {
            return Err("O HTML excede o limite da prévia.".into());
        }
        let expected = Arc::new(page);
        let hosted = expected.clone();
        let socket = TcpListener::bind(("127.0.0.1", 0))?;
        socket.set_nonblocking(true)?;
        let port = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let alive = stop.clone();
        let worker = thread::Builder::new()
            .name("gume-preview".into())
            .spawn(move || {
                while !alive.load(Ordering::Relaxed) {
                    match socket.accept() {
                        Ok((stream, _)) => {
                            let _ = serve(stream, port, &hosted);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(20))
                        }
                        Err(_) => break,
                    }
                }
            })?;
        let site = Self {
            port,
            expected,
            stop,
            worker: Some(worker),
        };
        site.verify()?;
        Ok(site)
    }
    pub fn verify(&self) -> Result<()> {
        if self.worker.as_ref().is_none_or(|w| w.is_finished()) {
            return Err("Prévia encerrada.".into());
        }
        verify_page(&self.url(), &self.expected)
    }
    pub fn open(&self) -> Result<()> {
        self.verify()?;
        use std::os::windows::process::CommandExt;
        let path = std::env::var_os("SystemRoot").ok_or("Windows indisponível")?;
        std::process::Command::new(std::path::PathBuf::from(path).join("explorer.exe"))
            .arg(self.url())
            .creation_flags(crate::engine::HIDDEN)
            .spawn()?;
        Ok(())
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
fn verify_page(url: &str, expected: &str) -> Result<()> {
    let response = crate::engine::api(2).get(url).call()?;
    if response.status() != 200
        || response.header("Content-Type") != Some("text/html; charset=utf-8")
        || response
            .header("Content-Length")
            .and_then(|n| n.parse::<usize>().ok())
            != Some(expected.len())
        || response.header("Transfer-Encoding").is_some()
    {
        return Err("Resposta inválida da prévia local.".into());
    }
    let mut body = response.into_reader();
    let mut buffer = [0u8; 8192];
    for part in expected.as_bytes().chunks(buffer.len()) {
        body.read_exact(&mut buffer[..part.len()])?;
        if &buffer[..part.len()] != part {
            return Err("O HTML servido difere da prévia esperada.".into());
        }
    }
    Ok(())
}
fn serve(mut s: TcpStream, port: u16, page: &str) -> std::io::Result<()> {
    s.set_write_timeout(Some(Duration::from_millis(700)))?;
    let start = std::time::Instant::now();
    let mut buf = [0u8; 8192];
    let mut n = 0;
    while n < buf.len() && !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
        let Some(left) = Duration::from_millis(650).checked_sub(start.elapsed()) else {
            return Ok(());
        };
        s.set_read_timeout(Some(left))?;
        let len = s.read(&mut buf[n..])?;
        if len == 0 {
            return Ok(());
        }
        n += len;
    }
    let Some((request, _)) = std::str::from_utf8(&buf[..n])
        .ok()
        .and_then(|r| r.split_once("\r\n\r\n"))
    else {
        return Ok(());
    };
    let mut lines = request.lines();
    let line = lines.next().unwrap_or("");
    let hosts = lines
        .filter_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| v.trim())
        })
        .collect::<Vec<_>>();
    if hosts != [format!("127.0.0.1:{port}")]
        || !matches!(line, "GET / HTTP/1.1" | "HEAD / HTTP/1.1")
    {
        return s.write_all(
            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        );
    }
    write!(
        s,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; sandbox allow-scripts allow-same-origin; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\nConnection: close\r\n\r\n",
        page.len()
    )?;
    if line.starts_with("GET ") {
        s.write_all(page.as_bytes())?
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_checked_and_closed() -> Result<()> {
        let body = "<html>olá</html>";
        let site = Site::start(body.into())?;
        let url = site.url();
        assert_eq!(crate::engine::api(2).get(&url).call()?.into_string()?, body);
        assert!(
            crate::engine::api(2)
                .get(&format!("{url}perfil.json"))
                .call()
                .is_err()
        );
        drop(site);
        assert!(crate::engine::api(1).get(&url).call().is_err());
        Ok(())
    }
    #[test]
    fn preview_checks_utf8_bytes_not_just_http_status() -> Result<()> {
        let expected = "<html>olá</html>";
        for (body, mime, ok) in [
            (expected, "text/html; charset=utf-8", true),
            ("<html>olé</html>", "text/html; charset=utf-8", false),
            ("<html>olá", "text/html; charset=utf-8", false),
            (expected, "text/plain; charset=utf-8", false),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let url = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
            let server = thread::spawn(move || -> std::io::Result<()> {
                let (mut peer, _) = listener.accept()?;
                peer.set_read_timeout(Some(Duration::from_secs(1)))?;
                let mut request = [0u8; 4096];
                let mut used = 0;
                while used < request.len() && !request[..used].windows(4).any(|b| b == b"\r\n\r\n")
                {
                    let read = peer.read(&mut request[used..])?;
                    if read == 0 {
                        break;
                    }
                    used += read;
                }
                assert!(request[..used].starts_with(b"GET "));
                write!(
                    peer,
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    expected.len()
                )
            });
            let observed = verify_page(&url, expected);
            server
                .join()
                .map_err(|_| "Servidor de teste interrompido.")??;
            assert_eq!(observed.is_ok(), ok, "{body}, {mime}");
            if body == "<html>olé</html>" {
                assert!(observed.unwrap_err().to_string().contains("difere"));
            }
        }
        Ok(())
    }
    #[test]
    fn incomplete_and_multiple_files() {
        for s in [
            "<html>",
            "<html><link href='a.css'></html>",
            "~~~html\n<html></html>\n~~~\n~~~js\nx\n~~~",
            "~~~html\n<html></html>\n~~~\n[Resposta cortada pelo limite",
        ] {
            assert!(html(s).is_none());
        }
        assert!(html("Resumo\n~~~html\n<html>ok</html>\n~~~").is_some());
    }
    #[test]
    fn gume_summary_keeps_result_without_commands() {
        let text = "Catálogo com busca e filtros.\nPara criar agora, rode no terminal:\n~~~bash\nmkdir hidden\n~~~\nFalta validar o carrinho.";
        let digest = summary(text, &history::blocks(text));
        assert!(digest.contains("busca") && digest.contains("Falta validar"));
        assert!(!digest.contains("terminal") && !digest.contains("hidden"));
    }
    #[test]
    fn shop_summary_reports_read_only_instead_of_empty_headings() {
        let text = "Existe `prova.txt`, estou em modo somente leitura — não posso criar arquivos.\n**O que foi feito**\n**O que falta**\n~~~html\n<html></html>\n~~~";
        let digest = summary(text, &history::blocks(text));
        assert!(digest.contains("sem confirmação") && !digest.contains("O que falta"));
    }
    #[test]
    fn folded_during_generation() {
        for text in [
            "~~~rust\nfn hidden()",
            "resumo\n~~~js\nhidden\n~~~",
            "<html>hidden",
        ] {
            let s = summary(text, &history::blocks(text));
            assert!(!s.is_empty() && !s.contains("hidden"))
        }
        assert!(summary("oi", &history::blocks("oi")).is_empty())
    }
}
