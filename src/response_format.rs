//! Optional local checks of the original visible answer. No history, tools or I/O.
use serde_json::Value;
const MAX_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_FIELDS: usize = 32;
const MAX_NAME_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Criterion<'a> {
    None,
    Json,
    ArrayLen(usize),
    /// Required names in a single object, or in every object of a nonempty array.
    RequiredFields(&'a [&'a str]),
    Interrupted,
}
impl Criterion<'_> {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => "Sem regra",
            Self::Json => "JSON puro",
            Self::ArrayLen(_) => "Quantidade exata de itens",
            Self::RequiredFields(_) => "Campos obrigatórios",
            Self::Interrupted => "Resposta interrompida",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Completion {
    Unknown,
    Complete,
    Limit,
    Stopped,
    Filtered,
    TransportIncomplete,
}
impl Completion {
    fn interruption(self) -> Option<&'static str> {
        match self {
            Self::Limit => Some("O motor informou limite de geração."),
            Self::Stopped => Some("O encerramento por Parar ou cancelamento foi registrado."),
            Self::Filtered => Some("O motor informou interrupção por filtragem."),
            Self::TransportIncomplete => Some("A conexão terminou sem confirmação da conclusão."),
            Self::Unknown | Self::Complete => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Pass,
    Fail,
    Unknown,
}
impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pass => "Atende",
            Self::Fail => "Não atende",
            Self::Unknown => "Não foi possível verificar",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    /// One-based line and byte column from the JSON parser.
    Json { line: usize, column: usize },
    /// One-based index in the list.
    Item { index: usize },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) status: Status,
    pub(crate) reason: &'static str,
    pub(crate) location: Option<Location>,
}
impl Report {
    fn new(status: Status, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            location: None,
        }
    }
    fn at(mut self, at: Location) -> Self {
        self.location = Some(at);
        self
    }
    pub(crate) fn message(self) -> String {
        let where_ = match self.location {
            Some(Location::Json { line, column }) => {
                format!(" (linha {line}, coluna em bytes {column})")
            }
            Some(Location::Item { index }) => format!(" (item {index})"),
            None => String::new(),
        };
        format!("{}: {}{where_}", self.status.label(), self.reason)
    }
}

// Ignore bracket bytes inside quoted JSON strings, including escaped quotes.
// This is a cost guard only. The serde parser validates syntax and complete consumption.
fn within_depth(input: &str) -> bool {
    let (mut depth, mut string, mut escape) = (0usize, false, false);
    for b in input.bytes() {
        if string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                string = false;
            }
        } else {
            match b {
                b'"' => string = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return false;
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}

pub(crate) fn verify(original: &str, criterion: Criterion<'_>, completion: Completion) -> Report {
    use Status::{Fail, Pass, Unknown};
    if criterion == Criterion::None {
        return Report::new(Unknown, "Nenhuma regra selecionada.");
    }
    if criterion == Criterion::Interrupted {
        return match (completion, completion.interruption()) {
            (Completion::Complete, _) => Report::new(Fail, "O motor informou conclusão normal."),
            (Completion::TransportIncomplete, Some(reason)) => Report::new(Unknown, reason),
            (_, Some(reason)) => Report::new(Pass, reason),
            _ => Report::new(Unknown, "O motivo da parada não está disponível."),
        };
    }
    if let Some(reason) = completion.interruption() {
        return Report::new(Unknown, reason);
    }
    if original.len() > MAX_BYTES {
        return Report::new(Unknown, "A resposta excede o limite local de 256 KiB.");
    }
    if !within_depth(original) {
        return Report::new(
            Unknown,
            "A resposta excede o limite local de 64 níveis de estrutura.",
        );
    }
    if let Criterion::RequiredFields(fields) = criterion {
        if fields.is_empty() {
            return Report::new(Unknown, "Preencha pelo menos um campo obrigatório.");
        }
        if fields.len() > MAX_FIELDS || fields.iter().any(|f| f.len() > MAX_NAME_BYTES) {
            return Report::new(
                Unknown,
                "A seleção excede o limite de 32 nomes de até 128 bytes.",
            );
        }
    }
    let value = match serde_json::from_str::<Value>(original) {
        Ok(value) => value,
        Err(err) => {
            let (status, reason) = if err.to_string().starts_with("number out of range") {
                (
                    Unknown,
                    "O número excede a faixa numérica do leitor JSON local.",
                )
            } else {
                (
                    Fail,
                    "Não é um valor JSON puro. Cercas Markdown e texto adicional não são aceitos.",
                )
            };
            return Report::new(status, reason).at(Location::Json {
                line: err.line().max(1),
                column: err.column().max(1),
            });
        }
    };
    match criterion {
        Criterion::Json => Report::new(
            Pass,
            "É um valor JSON válido. Isso não comprova o conteúdo.",
        ),
        Criterion::ArrayLen(expected) => match value.as_array() {
            Some(items) if items.len() == expected => Report::new(
                Pass,
                "A lista tem a quantidade pedida; itens repetidos contam.",
            ),
            Some(_) => Report::new(Fail, "A lista tem uma quantidade diferente da pedida."),
            None => Report::new(Fail, "O valor JSON não é uma lista."),
        },
        Criterion::RequiredFields(fields) => {
            let inspect = |item: &Value| {
                let Some(obj) = item.as_object() else {
                    return Report::new(Fail, "Era esperado um objeto JSON.");
                };
                if !fields.iter().all(|field| obj.contains_key(*field)) {
                    return Report::new(Fail, "Há pelo menos um campo obrigatório ausente.");
                }
                Report::new(
                    Pass,
                    "Todos os campos obrigatórios estão presentes. Os valores não foram validados.",
                )
            };
            if let Some(items) = value.as_array() {
                if items.is_empty() {
                    return Report::new(Fail, "A lista está vazia; não há objetos para verificar.");
                }
                for (i, item) in items.iter().enumerate() {
                    let report = inspect(item);
                    if report.status != Pass {
                        return report.at(Location::Item { index: i + 1 });
                    }
                }
                Report::new(
                    Pass,
                    "Todos os campos obrigatórios estão presentes em cada item. Os valores não foram validados.",
                )
            } else {
                inspect(&value)
            }
        }
        Criterion::None | Criterion::Interrupted => unreachable!("checked before JSON"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Completion::{Complete, Filtered, Limit, Stopped, TransportIncomplete};
    use Criterion::{ArrayLen, Interrupted, Json, RequiredFields};
    use Status::{Fail, Pass, Unknown};
    const FIELDS: &[&str] = &["código", "ativo"];
    const LITERAL: &str = "[Resposta interrompida: limite de tokens]";

    #[test]
    fn table_format() {
        let table = [
            (
                r#" {"ação":"olá \"mundo\" 🦀"}  "#,
                Json,
                Pass,
                "valor JSON válido",
            ),
            (r#"  "um valor" "#, Json, Pass, "valor JSON válido"),
            ("null", Json, Pass, "valor JSON válido"),
            ("42", Json, Pass, "valor JSON válido"),
            ("true", Json, Pass, "valor JSON válido"),
            ("", Json, Fail, "valor JSON puro"),
            (
                "\x60\x60\x60json\n[\"a\",\"b\"]\n\x60\x60\x60",
                Json,
                Fail,
                "Cercas Markdown",
            ),
            ("Segue: [\"a\",\"b\"]", Json, Fail, "texto adicional"),
            ("[\"a\",\"b\"]\nFim.", Json, Fail, "texto adicional"),
            ("{}[]", Json, Fail, "valor JSON puro"),
            ("{\n\"x\": tru\n}", Json, Fail, "valor JSON puro"),
            (
                r#""aspas \" e [[]{}] e barra \\\\""#,
                Json,
                Pass,
                "valor JSON válido",
            ),
            (r#""\u00e1""#, Json, Pass, "valor JSON válido"),
            ("1e+10000", Json, Unknown, "faixa numérica"),
            (r#"["a","a"]"#, ArrayLen(2), Pass, "itens repetidos"),
            (r#"["a","a"]"#, ArrayLen(1), Fail, "diferente"),
            ("[]", ArrayLen(0), Pass, "quantidade pedida"),
            ("7", ArrayLen(1), Fail, "não é uma lista"),
            (
                r#"{"ativo":null,"código":false}"#,
                RequiredFields(FIELDS),
                Pass,
                "valores não foram validados",
            ),
            (
                r#"{"ativo":true}"#,
                RequiredFields(FIELDS),
                Fail,
                "campo obrigatório ausente",
            ),
            (
                r#"[{"código":"a","ativo":7},{"código":null,"ativo":true}]"#,
                RequiredFields(FIELDS),
                Pass,
                "cada item",
            ),
            (
                r#"[{"código":1,"ativo":false},{"código":0}]"#,
                RequiredFields(FIELDS),
                Fail,
                "campo obrigatório ausente",
            ),
            (
                r#"[{"código":1,"ativo":true},42]"#,
                RequiredFields(FIELDS),
                Fail,
                "esperado um objeto",
            ),
            ("[]", RequiredFields(FIELDS), Fail, "lista está vazia"),
            ("false", RequiredFields(FIELDS), Fail, "esperado um objeto"),
            ("{}", RequiredFields(&[]), Unknown, "Preencha"),
            (
                "## título\n\n*Resposta livre.*",
                Criterion::None,
                Unknown,
                "Nenhuma regra",
            ),
        ];
        for (text, rule, expected, why) in table {
            let got = verify(text, rule, Complete);
            assert_eq!(got.status, expected, "{text:?}, {rule:?}");
            assert!(got.reason.contains(why), "{got:?}");
        }
    }
    #[test]
    fn table_termination_uses_metadata_not_words_in_answer() {
        let table = [
            (LITERAL, Interrupted, Complete, Fail, "conclusão normal"),
            (
                LITERAL,
                Interrupted,
                Completion::Unknown,
                Unknown,
                "não está disponível",
            ),
            ("normal", Interrupted, Completion::Unknown, Unknown, "não está disponível"),
            ("{}", Interrupted, Limit, Pass, "limite de geração"),
            ("{}", Interrupted, Filtered, Pass, "filtragem"),
            ("{}", Interrupted, Stopped, Pass, "Parar"),
            (
                "{",
                Interrupted,
                TransportIncomplete,
                Unknown,
                "conexão terminou",
            ),
            ("{}", Json, Limit, Unknown, "limite de geração"),
            ("{", Json, Stopped, Unknown, "Parar"),
            ("{", Json, Filtered, Unknown, "filtragem"),
            ("{}", Json, TransportIncomplete, Unknown, "conexão terminou"),
            ("{}", Json, Completion::Unknown, Pass, "valor JSON válido"),
        ];
        for (text, rule, end, expected, why) in table {
            let got = verify(text, rule, end);
            assert_eq!(got.status, expected);
            assert!(got.reason.contains(why), "{got:?}");
        }
    }
    #[test]
    fn limits_and_escaped_structure() {
        let max = format!("\"{}\"", "a".repeat(MAX_BYTES - 2));
        assert_eq!(verify(&max, Json, Complete).status, Pass);
        let too_large = format!("{max} ");
        assert_eq!(verify(&too_large, Json, Complete).status, Unknown);
        assert_eq!(verify(&too_large, Interrupted, Limit).status, Pass);
        let nested = |n: usize| format!("{}0{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(verify(&nested(MAX_DEPTH), Json, Complete).status, Pass);
        assert_eq!(
            verify(&nested(MAX_DEPTH + 1), Json, Complete).status,
            Unknown
        );
        let escaped = format!("\"{}\"", "\\\"[{}]\\\\á".repeat(MAX_DEPTH * 2));
        assert_eq!(verify(&escaped, Json, Complete).status, Pass);
        let name = "á".repeat(MAX_NAME_BYTES / 2 + 1);
        assert_eq!(
            verify("{}", RequiredFields(&[&name]), Complete).status,
            Unknown
        );
        assert_eq!(
            verify("{}", RequiredFields(&["x"; MAX_FIELDS + 1]), Complete).status,
            Unknown
        );
    }
    #[test]
    fn locations_and_text_borrow() {
        let original = String::from("[{\"código\":1,\"ativo\":true},{\"código\":7}]");
        let saved = original.as_bytes().to_vec();
        let r = verify(&original, RequiredFields(FIELDS), Complete);
        assert_eq!(r.location, Some(Location::Item { index: 2 }));
        assert!(r.message().contains("(item 2)"));
        assert_eq!(original.as_bytes(), saved);
        let r = verify("{\n\"código\":\n#}", Json, Complete);
        assert!(matches!(r.location, Some(Location::Json { line: 3, .. })));
        assert!(r.message().contains("linha 3"));
        assert_eq!(Json.label(), "JSON puro");
        assert_eq!(Pass.label(), "Atende");
        assert_eq!(Fail.label(), "Não atende");
        assert_eq!(Unknown.label(), "Não foi possível verificar");
    }
}
