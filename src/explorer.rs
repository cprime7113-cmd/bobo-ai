//! User-clicked local links reveal a filesystem item in Explorer. The only
//! production opener uses PIDLs/Explorer COM, never runs a command line or opens
//! the content of a clicked file.
use crate::{
    Result,
    local_paths::{Kind, Resolved, Scope, resolve},
};
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::{NonNull, null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{SysAllocStringLen, SysFreeString},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR},
        },
        UI::Shell::{
            Common::ITEMIDLIST, SHGetPathFromIDListEx, SHOpenFolderAndSelectItems,
            SHParseDisplayName,
        },
    },
    core::{BSTR, GUID, HRESULT},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RevealToken {
    path: PathBuf,
    kind: Kind,
    identity: (u32, u64),
}
impl RevealToken {
    /// Render-time evidence only. This conveys no authority to open anything.
    pub(crate) fn from_resolved(target: &Resolved) -> Self {
        Self {
            path: target.path.clone(),
            kind: target.kind,
            identity: target.identity(),
        }
    }
}

/// Testable last step. Must never open or execute the file's contents.
pub(crate) trait Opener {
    fn reveal(&self, path: &Path, kind: Kind) -> Result<()>;
}

/// Synchronous local filesystem/Shell work. Prefer a short-lived worker to
/// keep a slower volume or the Explorer COM server off the GUI event loop.
pub(crate) fn reveal(raw: &str, scope: Scope<'_>, expected: &RevealToken) -> Result<()> {
    reveal_with(raw, scope, expected, &Explorer)
}

pub(crate) fn reveal_with(
    raw: &str,
    scope: Scope<'_>,
    expected: &RevealToken,
    opener: &dyn Opener,
) -> Result<()> {
    let resolved =
        resolve(raw, scope).map_err(|_| "O caminho local não existe ou está indisponível.")?;
    if RevealToken::from_resolved(&resolved) != *expected {
        return Err("O local mudou. Reabra a conversa para atualizar o link.".into());
    }
    let result = opener.reveal(&resolved.path, resolved.kind);
    // Hold the resolver's file and ancestor handles across the entire call.
    drop(resolved);
    result
}

struct Explorer;
impl Opener for Explorer {
    fn reveal(&self, path: &Path, kind: Kind) -> Result<()> {
        let _com = Apartment::sta()?;
        let pidl = Pidl::checked(path)?;
        match kind {
            Kind::File => pidl.select(),
            Kind::Directory => ShellDispatch::new()?.explore(path),
        }
    }
}

fn success(status: HRESULT, message: &'static str) -> Result<()> {
    if status < 0 {
        Err(format!("{message} (0x{:08X}).", status as u32).into())
    } else {
        Ok(())
    }
}

struct Apartment;
impl Apartment {
    fn sta() -> Result<Self> {
        // SAFETY: null is required for the reserved parameter. Every successful
        // call (including S_FALSE) is balanced on this same calling thread.
        let status = unsafe {
            CoInitializeEx(
                null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        success(
            status,
            "Não foi possível iniciar a integração com o Explorador",
        )?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this scope has one successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
}

const MAX_SHELL_PATH: usize = 4096;

fn dos_path(path: &Path) -> Result<Vec<u16>> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        return Err("O local do Explorador não é um caminho de disco local.".into());
    }
    let wide: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .take(MAX_SHELL_PATH + 1)
        .collect();
    if wide.len() > MAX_SHELL_PATH || wide.contains(&0) {
        return Err("Caminho local inválido para o Explorador.".into());
    }
    Ok(wide)
}

struct Pidl(NonNull<ITEMIDLIST>);
impl Pidl {
    fn checked(path: &Path) -> Result<Self> {
        let mut wide = dos_path(path)?;
        wide.push(0);
        let mut raw = null_mut();
        // SAFETY: wide is terminated UTF-16; raw is initialized and writable.
        // A successfully returned PIDL is owned by us and freed with CoTaskMemFree.
        let status =
            unsafe { SHParseDisplayName(wide.as_ptr(), null_mut(), &mut raw, 0, null_mut()) };
        let pidl = NonNull::new(raw).map(Self);
        success(status, "O Explorador não conseguiu reconhecer o caminho")?;
        let pidl = pidl.ok_or("O Explorador não retornou um local válido.")?;

        let mut roundtrip = vec![0_u16; MAX_SHELL_PATH + 1];
        // SAFETY: PIDL stays alive; buffer size is provided in UTF-16 units.
        let valid = unsafe {
            SHGetPathFromIDListEx(
                pidl.0.as_ptr(),
                roundtrip.as_mut_ptr(),
                roundtrip.len() as u32,
                0,
            )
        } != 0;
        let end = roundtrip.iter().position(|&u| u == 0).unwrap_or(0);
        if !valid || end == 0 || roundtrip[..end] != wide[..wide.len() - 1] {
            return Err("O Explorador retornou um local diferente do caminho validado.".into());
        }
        Ok(pidl)
    }

    fn select(&self) -> Result<()> {
        // SAFETY: documented cidl=0 form takes one absolute ITEMIDLIST and
        // opens its parent with that item selected. This cannot invoke its
        // default verb. No rename, command parameters, or open-file mode.
        let hr = unsafe { SHOpenFolderAndSelectItems(self.0.as_ptr(), 0, null(), 0) };
        success(hr, "Não foi possível selecionar o arquivo no Explorador")
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: this list originated from SHParseDisplayName and is owned.
        unsafe { CoTaskMemFree(self.0.as_ptr().cast()) };
    }
}

// Microsoft IShellDispatch (Windows SDK Shldisp.h): IUnknown, IDispatch,
// then Application, Parent, NameSpace, BrowseForFolder, Windows, Open, Explore.
// We do not call the other slots or expose this interface outside this module.
#[repr(C)]
struct ShellDispatchVtable {
    _query_interface: *const c_void,
    _add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _members_before_explore: [*const c_void; 10],
    explore: unsafe extern "system" fn(*mut c_void, VARIANT) -> HRESULT,
}
const CLSID_SHELL: GUID = GUID::from_u128(0x13709620_c279_11ce_a49e_444553540000);
const IID_SHELL_DISPATCH: GUID = GUID::from_u128(0xd8f015c0_c278_11ce_a49e_444553540000);

struct ShellDispatch(NonNull<c_void>);
impl ShellDispatch {
    fn new() -> Result<Self> {
        let mut raw = null_mut();
        // SAFETY: initialized COM apartment, constant class and interface,
        // no aggregation, and an initialized out pointer.
        let status = unsafe {
            CoCreateInstance(
                &CLSID_SHELL,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_SHELL_DISPATCH,
                &mut raw,
            )
        };
        success(status, "Não foi possível obter o Explorador")?;
        Ok(Self(
            NonNull::new(raw).ok_or("O Explorador não está disponível.")?,
        ))
    }

    fn vtable(&self) -> &ShellDispatchVtable {
        // SAFETY: a live instance of the exact IShellDispatch IID was returned
        // by COM. The first pointer is its SDK-defined vtable.
        unsafe { &**self.0.as_ptr().cast::<*const ShellDispatchVtable>() }
    }

    fn explore(&self, path: &Path) -> Result<()> {
        let wide = dos_path(path)?;
        // SAFETY: SysAllocStringLen copies exactly len UTF-16 units; the Rust
        // buffer stays valid for the call and no null-termination is required.
        let bstr = unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) };
        if bstr.is_null() {
            return Err("Não foi possível construir o caminho do Explorador.".into());
        }
        let bstr = OwnedBstr(bstr);
        let arg = VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: VARIANT_0_0 {
                    vt: VT_BSTR,
                    Anonymous: VARIANT_0_0_0 { bstrVal: bstr.0 },
                    ..Default::default()
                },
            },
        };
        // SAFETY: valid interface pointer and by-value VT_BSTR, which remains
        // owned by us. Explore takes a folder, not a file or a command string.
        let status = unsafe { (self.vtable().explore)(self.0.as_ptr(), arg) };
        success(status, "Não foi possível abrir a pasta no Explorador")
    }
}
impl Drop for ShellDispatch {
    fn drop(&mut self) {
        // SAFETY: the one interface reference returned by CoCreateInstance.
        unsafe { (self.vtable().release)(self.0.as_ptr()) };
    }
}

struct OwnedBstr(BSTR);
impl Drop for OwnedBstr {
    fn drop(&mut self) {
        // SAFETY: owner of this non-null SysAllocStringLen allocation.
        unsafe { SysFreeString(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, fs};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Result<Self> {
            let path = std::env::temp_dir().join(format!(
                "gume-explorer-{}-{}",
                std::process::id(),
                crate::stamp()
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
        fn scope(&self) -> Scope<'_> {
            Scope {
                conversation: Some(&self.0),
                task: None,
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct Recorder(RefCell<Vec<(PathBuf, Kind)>>);
    impl Opener for Recorder {
        fn reveal(&self, path: &Path, kind: Kind) -> Result<()> {
            self.0.borrow_mut().push((path.to_owned(), kind));
            Ok(())
        }
    }

    #[test]
    fn click_reveals_existing_file_and_folder_by_kind() -> Result<()> {
        let temp = Fixture::new()?;
        let relative = "Ação, local";
        let folder = temp.0.join(relative);
        fs::create_dir(&folder)?;
        let raw_file = format!("{relative}/arquivo teste.html");
        fs::write(temp.0.join(&raw_file), "<p>Fixture somente.</p>")?;
        let fake = Recorder::default();
        let file = resolve(&raw_file, temp.scope())?;
        let dir = resolve(relative, temp.scope())?;
        let file_token = RevealToken::from_resolved(&file);
        let dir_token = RevealToken::from_resolved(&dir);
        reveal_with(&raw_file, temp.scope(), &file_token, &fake)?;
        reveal_with(relative, temp.scope(), &dir_token, &fake)?;
        assert_eq!(
            &*fake.0.borrow(),
            &[
                (file.path.clone(), Kind::File),
                (dir.path.clone(), Kind::Directory)
            ]
        );
        Ok(())
    }

    #[test]
    fn click_rejects_missing_invalid_replaced_and_new_kind_without_opening() -> Result<()> {
        let temp = Fixture::new()?;
        let raw = "arquivo.txt";
        let local = temp.0.join(raw);
        fs::write(&local, "fixture")?;
        let initial = resolve(raw, temp.scope())?;
        let token = RevealToken::from_resolved(&initial);
        drop(initial);
        let fake = Recorder::default();

        assert!(reveal_with("file:///C:/example", temp.scope(), &token, &fake).is_err());
        fs::rename(&local, temp.0.join("original preservado.txt"))?;
        assert!(reveal_with(raw, temp.scope(), &token, &fake).is_err());
        fs::write(&local, "fixture")?;
        assert!(reveal_with(raw, temp.scope(), &token, &fake).is_err());
        fs::remove_file(&local)?;
        fs::create_dir(&local)?;
        assert!(reveal_with(raw, temp.scope(), &token, &fake).is_err());
        assert!(fake.0.into_inner().is_empty());
        Ok(())
    }

    #[test]
    fn real_pidl_roundtrips_file_and_folder_without_opening_either() -> Result<()> {
        let temp = Fixture::new()?;
        fs::create_dir(temp.0.join("Ação, local"))?;
        fs::write(
            temp.0.join("Ação, local/arquivo teste.html"),
            "<p>Fixture somente.</p>",
        )?;
        let file = resolve("Ação, local/arquivo teste.html", temp.scope())?;
        let folder = resolve("Ação, local", temp.scope())?;
        let _com = Apartment::sta()?;
        let _pidl_file = Pidl::checked(&file.path)?;
        let _pidl_folder = Pidl::checked(&folder.path)?;
        Ok(())
    }
}
