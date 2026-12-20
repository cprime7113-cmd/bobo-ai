//! Deterministic skill drafts and non-overwriting local publication after review.
use crate::{
    Result,
    chat::safe,
    knowledge::{self, Draft},
    windows::regular,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Error, ErrorKind, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_CASE_SENSITIVE_INFO,
        FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        FileCaseSensitiveInfo, FileDispositionInfo, FileRenameInfo, GetFileInformationByHandleEx,
        SetFileInformationByHandle,
    },
};

const FOLDER: &str = "habilidades";
const MAX_NAME: usize = 48;
const MAX_CHARS: usize = 4_000;
const MAX_BYTES: usize = MAX_CHARS * 4;
const MAX_ENTRIES: usize = 4_096;
const SOLUTION_TITLE: &str = "Falha superada pelo verificador local: ";

pub(crate) fn draft_from_solution(draft: &Draft, writes: usize) -> Option<String> {
    if writes == 0 || !draft.validated_local || draft.category != "Solucoes-validadas" {
        return None;
    }
    // The Loop creates this title from allowlisted diagnostic identifiers. Never
    // feed the solution body, stdout, user paths, version fields or origin back
    // into the skill; its instructions are a fixed locally reviewed recipe.
    let signature = crate::bm25::error_signature(draft.title.strip_prefix(SOLUTION_TITLE)?);
    if signature.is_empty() {
        return None;
    }
    let detail = if signature.split_whitespace().any(|term| term == "E0382") {
        "Em Rust, procure a transferência de posse e o uso posterior. Confira se emprestar o valor atende à intenção antes de adicionar uma cópia."
    } else if signature.split_whitespace().any(|term| term == "E0308") {
        "Compare o tipo esperado com o inferido na assinatura e no ponto da chamada. Evite conversões que ocultem a incompatibilidade."
    } else if signature.starts_with("HTTP ") {
        "Compare o estado observado com o contrato da API e identifique se a operação ainda depende de uma etapa posterior. Não inclua credenciais nem registros privados."
    } else {
        "Relacione o diagnóstico a um símbolo e ao menor cenário afetado. Confira versões das dependências antes de aplicar uma correção."
    };
    let recipe = format!(
        "# Revisar falha recorrente: {signature}\n\n\
## Quando aplicar\n\
Use apenas quando a assinatura corresponder ao erro atual de um projeto autorizado. O verificador local voltou a passar após mudanças no projeto anterior; isso não identifica automaticamente a causa nem garante a mesma correção.\n\n\
## Procedimento\n\
1. Localize o primeiro diagnóstico e confirme o contexto do símbolo no código.\n\
2. {detail}\n\
3. Proponha a menor mudança verificável e preserve as revisões, permissões e limites do projeto.\n\
4. Quando autorizado, repita o verificador original. Só declare validação local do caso atual se ele terminar com código 0.\n\
5. Se o contexto divergir, explique a diferença em vez de presumir que a solução anterior se aplica.\n"
    );
    canonical_markdown(&recipe).ok()
}

fn basename(name: &str) -> Result<String> {
    if name.is_empty()
        || name.len() > MAX_NAME
        || !name.bytes().any(|b| b.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("Use um nome de até 48 caracteres: a-z, 0-9, - ou _.".into());
    }
    let reserved = [
        "backup",
        "loop",
        "copy",
        "compact",
        "status",
        "map",
        "mapa",
        "lsp",
        "conhecimento",
        "kb",
        "salvar-solucao",
        "salvar-habilidade",
        "init",
        "normal",
        "skill",
        "grill-me",
        "salty",
        "mcp",
        "con",
        "prn",
        "aux",
        "nul",
    ];
    let device = ["com", "lpt"].iter().any(|prefix| {
        name.strip_prefix(*prefix)
            .is_some_and(|tail| tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
    });
    if device || reserved.contains(&name) {
        return Err("Nome reservado; escolha outro nome para a habilidade.".into());
    }
    Ok(format!("{name}.md"))
}

fn percent_decode(input: &str) -> Option<String> {
    let mut out = Vec::with_capacity(input.len());
    let mut changed = false;
    let mut bytes = input.as_bytes();
    while let Some((&byte, rest)) = bytes.split_first() {
        if byte == b'%'
            && let [high, low, remaining @ ..] = rest
            && let Some(high) = char::from(*high).to_digit(16)
            && let Some(low) = char::from(*low).to_digit(16)
        {
            out.push((high * 16 + low) as u8);
            bytes = remaining;
            changed = true;
        } else {
            out.push(byte);
            bytes = rest;
        }
    }
    changed.then(|| String::from_utf8_lossy(&out).into_owned())
}

fn inspect_markdown(value: &str) -> Result<()> {
    if value.contains('\u{fffd}') || value.chars().any(|c| {
        matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
    }) {
        return Err("A habilidade contém caracteres invisíveis ou texto inválido.".into());
    }
    // Reuse the existing library privacy detector, including paths, PEM, auth
    // fields and tokens. The fixed metadata is never part of the skill.
    knowledge::prepare(Draft {
        title: "Prévia da habilidade local".into(),
        category: "Documentacoes".into(),
        source: "Habilidade local".into(),
        content: value.into(),
        version: None,
        ttl_days: 1,
        tags: vec![],
        project: None,
        validated_local: false,
    })
    .map(|_| ())
    .map_err(|_| {
        "Habilidade recusada: remova dados privados, segredos ou caracteres inválidos.".into()
    })
}

fn canonical_markdown(value: &str) -> Result<String> {
    if value.len() > MAX_BYTES {
        return Err("A habilidade ultrapassa o limite de 4.000 caracteres.".into());
    }
    let value = value.replace("\r\n", "\n");
    if value.trim().is_empty() || value.contains('\r') {
        return Err("O Markdown da habilidade está vazio ou inválido.".into());
    }
    let mut prepared = value.trim_end_matches('\n').to_owned();
    prepared.push('\n');
    if prepared.chars().count() > MAX_CHARS {
        return Err("A habilidade ultrapassa o limite de 4.000 caracteres.".into());
    }
    inspect_markdown(&prepared)?;
    let mut encoded = prepared.clone();
    for _ in 0..2 {
        let Some(decoded) = percent_decode(&encoded) else {
            return Ok(prepared);
        };
        inspect_markdown(&decoded)?;
        encoded = decoded;
    }
    if percent_decode(&encoded).is_some() {
        return Err("Habilidade recusada: há texto codificado em excesso.".into());
    }
    Ok(prepared)
}

fn directory(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attrs = file.metadata()?.file_attributes();
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Pasta de habilidades não é um diretório regular.",
        ));
    }
    Ok(file)
}

fn guard_root(root: &Path) -> Result<(PathBuf, Vec<File>)> {
    let canonical = safe(root, ".")?;
    let mut guard = Vec::new();
    let ancestors = canonical.ancestors().collect::<Vec<_>>();
    for ancestor in ancestors.into_iter().rev() {
        guard.push(directory(ancestor)?);
    }
    if safe(root, ".")? != canonical {
        return Err("A raiz de instalação mudou durante a operação.".into());
    }
    Ok((canonical, guard))
}

fn skill_dir(root: &Path, create: bool) -> Result<Option<(PathBuf, File)>> {
    let path = safe(root, FOLDER)?;
    let file = match directory(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound && !create => return Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            directory(&path)?
        }
        Err(e) => return Err(e.into()),
    };
    if safe(root, FOLDER)? != path {
        return Err("A pasta de habilidades mudou durante a operação.".into());
    }
    let mut case = FILE_CASE_SENSITIVE_INFO::default();
    // Fail closed if the directory could distinguish case; lookup of existing
    // skills is case-insensitive and must not become ambiguous under races.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileCaseSensitiveInfo,
            std::ptr::from_mut(&mut case).cast(),
            size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Não foi possível verificar diferenciação de nomes na pasta de habilidades: {}",
            Error::last_os_error()
        )
        .into());
    }
    if case.Flags != 0 {
        return Err(
            "A pasta distingue maiúsculas e minúsculas; não é possível garantir um nome único."
                .into(),
        );
    }
    Ok(Some((path, file)))
}

fn vacant(path: &Path, name: &str) -> Result<()> {
    for (index, entry) in fs::read_dir(path)?.enumerate() {
        if index == MAX_ENTRIES {
            return Err("Pasta de habilidades acima do limite para verificar nomes.".into());
        }
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|filename| filename.eq_ignore_ascii_case(name))
        {
            return Err("Já existe uma habilidade com esse nome. Nada foi sobrescrito.".into());
        }
    }
    Ok(())
}

pub(crate) fn prepare(root: &Path, name: &str, markdown: &str) -> Result<String> {
    let filename = basename(name)?;
    let body = canonical_markdown(markdown)?;
    let (root, _root_guard) = guard_root(root)?;
    if let Some((dir, _guard)) = skill_dir(&root, false)? {
        vacant(&dir, &filename)?;
    }
    Ok(body)
}

struct Temporary {
    file: File,
    published: bool,
}
impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.published {
            let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // Clean up only this open file, never a new object at a reused path.
            unsafe {
                SetFileInformationByHandle(
                    self.file.as_raw_handle(),
                    FileDispositionInfo,
                    std::ptr::from_mut(&mut disposition).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
    }
}

fn publish(file: &File, target: &Path) -> std::io::Result<()> {
    if !target.is_absolute() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Destino da habilidade não é absoluto.",
        ));
    }
    let name = target
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let filename_bytes = (name.len() - 1) * size_of::<u16>();
    let length = size_of::<FILE_RENAME_INFO>() + filename_bytes;
    let mut buffer = vec![0usize; length.div_ceil(size_of::<usize>())];
    let ptr = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // FileRenameInfo receives the absolute destination, with RootDirectory
    // null and ReplaceIfExists false. Its UTF-16 tail includes a terminating NUL.
    let ok = unsafe {
        (*ptr).FileNameLength = filename_bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            ptr.cast(),
            length as u32,
        )
    };
    if ok == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn save(root: &Path, name: &str, prepared_markdown: &str) -> Result<String> {
    let filename = basename(name)?;
    if canonical_markdown(prepared_markdown)? != prepared_markdown {
        return Err("A habilidade mudou desde a prévia. Revise novamente.".into());
    }
    let (root, _root_guard) = guard_root(root)?;
    let (dir, _directory_guard) = skill_dir(&root, true)?.ok_or("Pasta de habilidades ausente.")?;
    vacant(&dir, &filename)?;
    let final_relative = format!("{FOLDER}/{filename}");
    let target = safe(&root, &final_relative)?;
    let tmp = format!(
        "{FOLDER}/.skill-{}-{}.tmp",
        std::process::id(),
        crate::stamp()
    );
    let temp = safe(&root, &tmp)?;
    let mut file = Temporary {
        file: OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&temp)?,
        published: false,
    };
    file.file.write_all(prepared_markdown.as_bytes())?;
    file.file.sync_all()?;
    regular(&temp)?;
    vacant(&dir, &filename)?;
    if target.parent() != Some(dir.as_path()) || safe(&root, &final_relative)? != target {
        return Err("A pasta de habilidades mudou antes da gravação.".into());
    }
    if let Err(e) = publish(&file.file, &target) {
        if e.kind() == ErrorKind::AlreadyExists {
            return Err("Já existe uma habilidade com esse nome. Nada foi sobrescrito.".into());
        }
        return Err(format!("Falha na publicação atômica da habilidade: {e}").into());
    }
    file.published = true;
    drop(file);
    let mut verified = Vec::new();
    regular(&target)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut verified)?;
    if verified != prepared_markdown.as_bytes() {
        return Err("A gravação foi feita, mas a verificação dos bytes falhou.".into());
    }
    Ok(format!("Habilidade salva em {final_relative}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Result<Self> {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            for _ in 0..32 {
                let root = std::env::temp_dir().join(format!(
                    "bobo-skill-{}-{}-{}",
                    std::process::id(),
                    crate::stamp(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&root) {
                    Ok(()) => return Ok(Self(root)),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            Err("Não foi possível reservar um diretório exclusivo de teste.".into())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let dir = self.0.join(FOLDER);
            for filename in ["race.md", "SALVA.md", "salty.md", "fixture.md"] {
                let _ = fs::remove_file(dir.join(filename));
            }
            let _ = fs::remove_dir(dir);
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn deterministic_draft_uses_only_the_verified_signature() {
        let mut draft = Draft {
            title: format!("{SOLUTION_TITLE}E0382"),
            category: "Solucoes-validadas".into(),
            content: "Rótulo de teste privado, não deve ser repetido.".into(),
            source: r"C:\Users\Example\private.log".into(),
            version: Some("valor de teste".into()),
            ttl_days: 1,
            tags: vec![],
            project: None,
            validated_local: true,
        };
        assert!(draft_from_solution(&draft, 0).is_none());
        let recipe = draft_from_solution(&draft, 1).expect("receita de erro conhecido");
        assert!(recipe.contains("E0382") && recipe.contains("transferência de posse"));
        assert!(
            !recipe.contains("private")
                && !recipe.contains("Rótulo")
                && !recipe.contains("valor de teste")
        );
        assert!(recipe.chars().count() <= MAX_CHARS);
        draft.validated_local = false;
        assert!(draft_from_solution(&draft, 1).is_none());
    }

    #[test]
    fn rejects_private_markdown_and_reserved_names() -> Result<()> {
        let root = Fixture::new()?;
        for private in [
            "password=fixture-only",
            r"Consulte C:\Users\Example\fixture.txt",
            "-----BEGIN PRIVATE KEY-----\nfixture\n-----END PRIVATE KEY-----",
            "password%3Dfixture-only",
        ] {
            assert!(prepare(&root.0, "fixture", private).is_err());
        }
        for invalid in [
            "grill-me",
            "salty",
            "status",
            "mapa",
            "loop",
            "salvar-habilidade",
            "con",
            "lpt7",
            "Upper",
            "",
        ] {
            assert!(prepare(&root.0, invalid, "Uma nota limpa.").is_err());
        }
        assert!(prepare(&root.0, "fixture", &"á".repeat(MAX_CHARS)).is_err());
        assert!(!root.0.join(FOLDER).exists(), "prévia não cria pasta");
        Ok(())
    }

    #[test]
    fn skill_preview_is_exact_and_case_insensitive_collisions_are_refused() -> Result<()> {
        let root = Fixture::new()?;
        let dir = root.0.join(FOLDER);
        fs::create_dir(&dir)?;
        fs::write(dir.join("SALVA.md"), "existente\n")?;
        fs::write(dir.join("salty.md"), "original\n")?;
        assert!(prepare(&root.0, "salva", "outra receita").is_err());
        assert!(save(&root.0, "salva", "outra receita\n").is_err());
        assert!(save(&root.0, "fixture", "texto sem prévia canônica").is_err());
        let preview = prepare(&root.0, "fixture", "# Receita\r\n\r\nTeste.\r\n")?;
        assert_eq!(preview, "# Receita\n\nTeste.\n");
        save(&root.0, "fixture", &preview)?;
        assert_eq!(fs::read(dir.join("fixture.md"))?, preview.as_bytes());
        assert_eq!(fs::read_to_string(dir.join("SALVA.md"))?, "existente\n");
        assert_eq!(fs::read_to_string(dir.join("salty.md"))?, "original\n");
        Ok(())
    }

    #[test]
    fn concurrent_confirmations_never_replace_the_winner() -> Result<()> {
        let root = Fixture::new()?;
        let first = prepare(&root.0, "race", "Primeira prévia.")?;
        let second = prepare(&root.0, "race", "Segunda prévia.")?;
        let barrier = std::sync::Barrier::new(2);
        let (a, b) = std::thread::scope(|s| {
            let first = s.spawn(|| {
                barrier.wait();
                save(&root.0, "race", &first)
            });
            let second = s.spawn(|| {
                barrier.wait();
                save(&root.0, "race", &second)
            });
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_ne!(a.is_ok(), b.is_ok(), "exatamente uma gravação: {a:?} {b:?}");
        let content = fs::read_to_string(root.0.join(FOLDER).join("race.md"))?;
        assert_eq!(content, if a.is_ok() { first } else { second });
        assert_eq!(
            fs::read_dir(root.0.join(FOLDER))?.count(),
            1,
            "nenhum temporário"
        );
        Ok(())
    }
}
