//! Bounded JSON-RPC framing and exact LSP position/Windows URI conversion.
use serde_json::{Value, json};
use std::{
    io::{self, Error, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_HEADER: usize = 4096;

fn invalid(message: &str) -> io::Error {
    Error::new(io::ErrorKind::InvalidData, message)
}

fn length(header: &str) -> io::Result<usize> {
    let mut length = None;
    let mut content_type = false;
    for line in header.split("\r\n") {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid("Cabeçalho LSP inválido"))?;
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some()
                || value.is_empty()
                || value.len() > 8
                || !value.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(invalid("Content-Length inválido"));
            }
            let size = value
                .parse::<usize>()
                .map_err(|_| invalid("Content-Length inválido"))?;
            if !(1..=MAX_FRAME).contains(&size) {
                return Err(invalid("Frame LSP fora do limite"));
            }
            length = Some(size);
        } else if name.eq_ignore_ascii_case("Content-Type") && !content_type {
            content_type = true;
            let mut parts = value.split(';').map(str::trim);
            if !parts
                .next()
                .is_some_and(|mime| mime.eq_ignore_ascii_case("application/vscode-jsonrpc"))
                || parts.any(|p| {
                    !p.split_once('=').is_some_and(|(key, value)| {
                        key.trim().eq_ignore_ascii_case("charset")
                            && (value.trim().eq_ignore_ascii_case("utf-8")
                                || value.trim().eq_ignore_ascii_case("utf8"))
                    })
                })
            {
                return Err(invalid("Content-Type LSP inválido"));
            }
        } else {
            return Err(invalid("Cabeçalho LSP não reconhecido"));
        }
    }
    length.ok_or_else(|| invalid("Content-Length ausente"))
}

pub(crate) fn valid_id(id: &Value) -> bool {
    id.as_i64().is_some()
        || id
            .as_str()
            .is_some_and(|s| s.len() <= 128 && !s.chars().any(char::is_control))
}

fn validate(message: &Value) -> io::Result<()> {
    let object = message
        .as_object()
        .ok_or_else(|| invalid("Objeto JSON-RPC esperado"))?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("Versão JSON-RPC inválida"));
    }
    if let Some(method) = object.get("method") {
        if !method
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
            || object.contains_key("result")
            || object.contains_key("error")
            || object.get("id").is_some_and(|id| !valid_id(id))
            || object
                .get("params")
                .is_some_and(|v| !v.is_array() && !v.is_object() && !v.is_null())
        {
            return Err(invalid("Método JSON-RPC inválido"));
        }
    } else if !object.get("id").is_some_and(valid_id)
        || object.contains_key("result") == object.contains_key("error")
        || object.get("error").is_some_and(|error| {
            error["code"].as_i64().is_none() || error["message"].as_str().is_none()
        })
    {
        return Err(invalid("Resposta JSON-RPC inválida"));
    }
    Ok(())
}

pub(crate) fn read(reader: &mut impl Read) -> io::Result<Option<Value>> {
    let mut header = Vec::with_capacity(128);
    let mut byte = [0u8];
    while header.len() < MAX_HEADER {
        match reader.read(&mut byte) {
            Ok(0) if header.is_empty() => return Ok(None),
            Ok(0) => return Err(invalid("Cabeçalho LSP incompleto")),
            Ok(_) => header.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        if header.ends_with(b"\r\n\r\n") {
            let header = &header[..header.len() - 4];
            if !header
                .iter()
                .all(|b| matches!(*b, b' '..=b'~' | b'\r' | b'\n' | b'\t'))
            {
                return Err(invalid("Cabeçalho LSP não ASCII"));
            }
            let header =
                std::str::from_utf8(header).map_err(|_| invalid("Cabeçalho LSP inválido"))?;
            let mut body = vec![0; length(header)?];
            reader.read_exact(&mut body)?;
            let message = serde_json::from_slice(&body)?;
            validate(&message)?;
            return Ok(Some(message));
        }
    }
    Err(invalid("Cabeçalho LSP excede o limite"))
}

pub(crate) fn write(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    validate(message)?;
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_FRAME {
        return Err(invalid("Frame LSP fora do limite"));
    }
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

pub(crate) fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
pub(crate) fn notify(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
pub(crate) fn reply(id: &Value, payload: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":payload})
}
pub(crate) fn unsupported(id: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Método não suportado"}})
}

fn component_valid(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && !s.ends_with(['.', ' '])
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, ':' | '\\' | '/' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

fn drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

pub(crate) fn plain_windows_path(path: &Path) -> io::Result<String> {
    let s = path
        .to_str()
        .ok_or_else(|| invalid("Caminho LSP não é UTF-8"))?;
    let s = s.strip_prefix(r"\\?\").unwrap_or(s).replace('\\', "/");
    if s.len() > 4096 || !s.get(..2).is_some_and(drive) || s.as_bytes().get(2) != Some(&b'/') {
        return Err(invalid("Use um caminho Windows absoluto de disco local"));
    }
    if !s[3..].is_empty() && !s[3..].split('/').all(component_valid) {
        return Err(invalid("Componente de caminho LSP inválido"));
    }
    Ok(format!("{}{}", s[..1].to_ascii_uppercase(), &s[1..]))
}

pub(crate) fn path_uri(path: &Path) -> io::Result<String> {
    use std::fmt::Write as _;
    let path = plain_windows_path(path)?;
    let mut uri = format!("file:///{}", &path[..3]);
    for byte in path[3..].bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Ok(uri)
}

fn decode_segment(s: &str) -> io::Result<String> {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut bytes = Vec::with_capacity(s.len());
    let mut chars = s.bytes();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let high = chars
                .next()
                .and_then(hex)
                .ok_or_else(|| invalid("Escape URI inválido"))?;
            let low = chars
                .next()
                .and_then(hex)
                .ok_or_else(|| invalid("Escape URI inválido"))?;
            bytes.push(high * 16 + low);
        } else if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b':'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b'@'
            )
        {
            bytes.push(b);
        } else {
            return Err(invalid("Caractere URI inválido"));
        }
    }
    String::from_utf8(bytes).map_err(|_| invalid("Escape URI não é UTF-8"))
}

pub(crate) fn uri_path(uri: &str) -> io::Result<PathBuf> {
    if uri.len() > 8192
        || !uri
            .get(..8)
            .is_some_and(|head| head.eq_ignore_ascii_case("file:///"))
    {
        return Err(invalid("Somente URI de arquivo local sem autoridade"));
    }
    let (disk, rest) = uri[8..]
        .split_once('/')
        .ok_or_else(|| invalid("Disco ausente"))?;
    let disk = decode_segment(disk)?;
    if !drive(&disk) {
        return Err(invalid("Disco inválido na URI"));
    }
    let mut path = format!("{}\\", disk.to_ascii_uppercase());
    if !rest.is_empty() {
        let mut segments = rest.split('/').peekable();
        while let Some(segment) = segments.next() {
            let decoded = decode_segment(segment)?;
            if !component_valid(&decoded) {
                return Err(invalid("Componente URI inválido"));
            }
            path.push_str(&decoded);
            if segments.peek().is_some() {
                path.push('\\');
            }
        }
    }
    Ok(PathBuf::from(path))
}

pub(crate) fn byte_to_utf16(line: &str, byte: usize) -> Option<usize> {
    Some(line.get(..byte)?.encode_utf16().count())
}

pub(crate) fn utf16_to_byte(line: &str, units: usize) -> Option<usize> {
    let mut position = 0;
    for (byte, c) in line.char_indices() {
        if position == units {
            return Some(byte);
        }
        position += c.len_utf16();
        if position > units {
            return None;
        }
    }
    (position == units).then_some(line.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_jsonrpc_round_trip_and_eof() {
        let inner = request(4, "textDocument/definition", json!({"label":"ação🚀"}));
        let mut wire = Vec::new();
        write(&mut wire, &inner).unwrap();
        write(&mut wire, &notify("exit", Value::Null)).unwrap();
        let mut reader = wire.as_slice();
        assert_eq!(read(&mut reader).unwrap(), Some(inner));
        assert_eq!(read(&mut reader).unwrap().unwrap()["method"], "exit");
        assert_eq!(read(&mut reader).unwrap(), None);
        let body = br#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let wire = [
            format!("cONTENT-lENGTH: {}\r\n\r\n", body.len()).as_bytes(),
            body,
        ]
        .concat();
        assert!(read(&mut wire.as_slice()).unwrap().is_some());
    }

    #[test]
    fn invalid_framing_and_types_rejected() {
        for raw in [
            "Content-Length: -1\r\n\r\n",
            "Content-Length: 8388609\r\n\r\n",
            "Content-Length: 1\r\nContent-Length: 1\r\n\r\nx",
            "Content-Length: 4\r\n\r\n{}",
            "Content-Length: 3\r\n\r\nabc",
            "Content-Length: 2\r\n\r\n{}",
        ] {
            assert!(read(&mut raw.as_bytes()).is_err());
        }
        assert!(
            write(
                &mut Vec::new(),
                &json!({"jsonrpc":"2.0","id":false,"result":null})
            )
            .is_err()
        );
    }

    #[test]
    fn windows_uri_and_utf16_round_trip() {
        let path = Path::new(r"D:\projeto público\ação🚀 #1.rs");
        let uri = path_uri(path).unwrap();
        assert_eq!(
            uri,
            "file:///D:/projeto%20p%C3%BAblico/a%C3%A7%C3%A3o%F0%9F%9A%80%20%231.rs"
        );
        assert_eq!(uri_path(&uri).unwrap(), path);
        assert_eq!(
            uri_path("file:///d%3A/proj/a.rs").unwrap(),
            Path::new(r"D:\proj\a.rs")
        );
        for uri in [
            "file:///D:/proj/a%20",
            "https://example.org/a.rs",
            "file:///D:/proj/a%ZZ.rs",
        ] {
            assert!(uri_path(uri).is_err());
        }
        let content = "açã🚀é";
        let mut units = 0;
        for (byte, c) in content.char_indices() {
            assert_eq!(byte_to_utf16(content, byte), Some(units));
            assert_eq!(utf16_to_byte(content, units), Some(byte));
            if c.len_utf16() == 2 {
                assert_eq!(utf16_to_byte(content, units + 1), None);
            }
            units += c.len_utf16();
        }
        assert_eq!(utf16_to_byte(content, units), Some(content.len()));
        assert_eq!(byte_to_utf16(content, 2), None);
    }
}
