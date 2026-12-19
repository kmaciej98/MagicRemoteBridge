// SPDX-License-Identifier: Apache-2.0

//! Access rights of files and folders.
//!
//! Every user may create folders in ProgramData. So the folder of this program may already be there, made by somebody who
//! wants to read the keys or to slip in settings of their own.

use std::{
    ffi::c_void,
    fs::{self, File},
    os::windows::{fs::MetadataExt, io::OwnedHandle},
    path::{Path, PathBuf},
};

use windows::{
    core::{BOOL, PCWSTR, PWSTR},
    Win32::{
        Foundation::{LocalFree, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, LUID},
        Security::{
            AdjustTokenPrivileges,
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW,
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, IsWellKnownSid,
            LookupPrivilegeValueW, WinBuiltinAdministratorsSid, WinLocalSystemSid, ACL,
            DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use super::{own, random_hex, raw, wide};
use crate::{error::Context, paths, Error, Result};

/// SYSTEM and administrators everything. Users may only go through, to the file they are allowed to read.
const DATA_FOLDER: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a0;;;BU)";
/// Like any folder in Program Files: users may read and run, administrators everything.
const INSTALL_FOLDER: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
pub const PRIVATE_FILE: &str = "O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)";
pub const USERS_MAY_READ: &str = "O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;BU)";
/// A file in the install folder. No ordinary process of the user belongs to the owner.
pub const PROGRAM_FILE: &str = "O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";

pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    /// From the string form (SDDL).
    pub fn parse(text: &str) -> Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let wide = wide(text);
        // SAFETY: Both pointers are valid for the call.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &wide,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .context("preparing access rights")?;
        Ok(Self(descriptor))
    }

    /// Reads owner and access rights of a file or folder that was opened with READ_CONTROL.
    fn of(object: &OwnedHandle) -> Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: The handle is valid, the pointer is for the result.
        let result = unsafe {
            GetSecurityInfo(
                raw(object),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        };
        result.ok().context("reading access rights")?;
        Ok(Self(descriptor))
    }

    fn belongs_to_system(&self) -> Result<bool> {
        let owner = self.owner()?;
        let is = |kind| {
            // SAFETY: `owner` points into the descriptor, which is still there.
            unsafe { IsWellKnownSid(owner, kind) }.as_bool()
        };
        Ok(is(WinLocalSystemSid) || is(WinBuiltinAdministratorsSid))
    }

    /// Owner and access rights in a form that can be compared.
    fn to_text(&self) -> Result<String> {
        let mut text = PWSTR::null();
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        // SAFETY: The descriptor is valid, the pointer is for the result.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                self.0,
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )
        }
        .context("reading access rights")?;
        // SAFETY: On success it is a null-terminated string.
        let result = unsafe { text.to_hstring() }.to_string_lossy();
        // SAFETY: Windows allocated it for us with LocalAlloc.
        unsafe { LocalFree(Some(HLOCAL(text.as_ptr().cast()))) };
        // AI only says that Windows has seen to the inheritance.
        Ok(result.replace("D:PAI", "D:P"))
    }

    /// The result must not outlive `self`.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }

    pub fn as_raw(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    /// The result points into `self`.
    fn owner(&self) -> Result<PSID> {
        let mut owner = PSID::default();
        // SAFETY: The descriptor is valid, the other pointers are for results.
        unsafe { GetSecurityDescriptorOwner(self.0, &mut owner, &mut BOOL::default()) }
            .context("reading an owner")?;
        Ok(owner)
    }

    /// The result points into `self`.
    fn dacl(&self) -> Result<*const ACL> {
        let (mut present, mut dacl) = (BOOL::default(), std::ptr::null_mut());
        // SAFETY: The descriptor is valid, the other pointers are for results.
        unsafe { GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut BOOL::default()) }
            .context("reading access rights")?;
        Ok(dacl)
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: Windows allocated it for us with LocalAlloc.
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// Creates a file that must not exist yet, with exactly the given access rights.
pub fn create_file(path: &Path, rights: &str) -> Result<File> {
    let descriptor = SecurityDescriptor::parse(rights)?;
    let attributes = descriptor.attributes();
    let name = wide(path);
    // SAFETY: The name and the attributes are valid for the call.
    let handle = unsafe {
        CreateFileW(
            &name,
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .context(format_args!("creating {}", path.display()))?;
    // SAFETY: The handle is new and nobody else has it.
    Ok(unsafe { own(handle) }.into())
}

/// Makes sure that the folder with the settings exists and that nobody but administrators can change or read it.
pub fn prepare_data_folder() -> Result<()> {
    prepare_folder(&paths::data_folder()?, DATA_FOLDER)
}

/// Makes sure that the folder of the program exists and that only administrators can change it.
pub fn prepare_install_folder() -> Result<()> {
    prepare_folder(&paths::install_folder()?, INSTALL_FOLDER)
}

fn prepare_folder(path: &Path, rights: &str) -> Result<()> {
    let descriptor = SecurityDescriptor::parse(rights)?;
    let name = wide(path);
    // Somebody could create the folder again just after it was moved away. They win a race at most a few times, and then
    // there is an error, never an unsafe folder.
    for _ in 0..3 {
        let attributes = descriptor.attributes();
        // SAFETY: The name and the attributes are valid for the call.
        match unsafe { CreateDirectoryW(&name, Some(&attributes)) } {
            Ok(()) => return Ok(()),
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
            Err(e) => return Err(e).context(format_args!("creating {}", path.display())),
        }
        if take_over(path, &descriptor)? {
            return Ok(());
        }
        // Who made it can still have it open or change its rights, so it cannot be repaired. It is kept for the user to see.
        let mut aside = path.as_os_str().to_owned();
        aside.push(format!(".untrusted-{}", random_hex(4)));
        fs::rename(path, PathBuf::from(aside)).context(format_args!(
            "moving away {}, which an unknown user created. If a program uses it, close that program or restart Windows",
            path.display()
        ))?;
    }
    Err(Error::Other(format!(
        "somebody keeps creating {}",
        path.display()
    )))
}

/// Resets the rights of an existing folder. Returns false if it is a link, or if it or something in it belongs to somebody
/// else than the system or the administrators.
fn take_over(path: &Path, descriptor: &SecurityDescriptor) -> Result<bool> {
    // The rights may exclude even administrators. Without these privileges, opening fails and says why.
    for privilege in [SE_TAKE_OWNERSHIP_NAME, SE_RESTORE_NAME, SE_BACKUP_NAME] {
        enable_privilege(privilege)?;
    }
    // Not shared for deletion: nobody can replace the folder while it is being looked at.
    let folder = open_itself(path, READ_CONTROL.0 | WRITE_DAC.0 | WRITE_OWNER.0)?;
    // A link to another place. Moved away like a folder of somebody else.
    if is_link(&folder)? {
        return Ok(false);
    }
    let current = SecurityDescriptor::of(&folder)?;
    if !current.belongs_to_system()? {
        return Ok(false);
    }
    // If the rights are right, they always were, and only administrators put things there. That must not be judged by its
    // owner: a file that an administrator copied belongs to their account.
    if current.to_text()? == descriptor.to_text()? {
        return Ok(true);
    }
    let information = OWNER_SECURITY_INFORMATION
        | DACL_SECURITY_INFORMATION
        | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: The handle is open with the rights this needs, owner and DACL point into `descriptor`.
    let result = unsafe {
        SetSecurityInfo(
            raw(&folder),
            SE_FILE_OBJECT,
            information,
            Some(descriptor.owner()?),
            None,
            Some(descriptor.dacl()?),
            None,
        )
    };
    result
        .ok()
        .context(format_args!("securing {}", path.display()))?;
    // From now on nobody can add anything, so what is found now is all there is.
    content_belongs_to_system(path)
}

fn content_belongs_to_system(folder: &Path) -> Result<bool> {
    for entry in fs::read_dir(folder).context(format_args!("listing {}", folder.display()))? {
        let path = entry.context("listing a folder")?.path();
        let opened = open_itself(&path, READ_CONTROL.0)?;
        if is_link(&opened)? || !SecurityDescriptor::of(&opened)?.belongs_to_system()? {
            return Ok(false);
        }
        if path.is_dir() && !content_belongs_to_system(&path)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Opens a file or folder, and if it is a link, then the link and not what it points to. While it is open for reading, nobody
/// can delete, move or replace it.
fn open_itself(path: &Path, access: u32) -> Result<OwnedHandle> {
    let name = wide(path);
    // SAFETY: The name is valid for the call.
    let handle = unsafe {
        CreateFileW(
            &name,
            access | FILE_READ_ATTRIBUTES.0 | FILE_READ_DATA.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .context(format_args!("opening {}", path.display()))?;
    // SAFETY: The handle is new and nobody else has it.
    Ok(unsafe { own(handle) })
}

fn is_link(object: &OwnedHandle) -> Result<bool> {
    let file = File::from(object.try_clone().context("copying a handle")?);
    let attributes = file
        .metadata()
        .context("looking at a file")?
        .file_attributes();
    Ok(attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

/// Privileges that a token has are off until they are asked for. A missing one is not an error here, what needs it fails.
pub fn enable_privilege(name: PCWSTR) -> Result<()> {
    let mut token = HANDLE::default();
    // SAFETY: The process handle is always valid, the token handle is for the result.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .context("opening the process token")?;
    // SAFETY: The handle is new and nobody else has it.
    let token = unsafe { own(token) };
    let mut id = LUID::default();
    // SAFETY: The name is a constant from Windows, `id` is for the result.
    unsafe { LookupPrivilegeValueW(None, name, &mut id) }.context("looking up a privilege")?;
    let wanted = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: id,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: The token was opened for this and `wanted` contains as many entries as it says.
    unsafe { AdjustTokenPrivileges(raw(&token), false, Some(&wanted), 0, None, None) }
        .context("enabling a privilege")
}

/// A pointer for Windows functions that take any type.
pub fn as_void<T>(value: &T) -> *const c_void {
    std::ptr::from_ref(value).cast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};

    #[test]
    fn all_rights_are_valid() {
        for text in [
            DATA_FOLDER,
            INSTALL_FOLDER,
            PRIVATE_FILE,
            USERS_MAY_READ,
            PROGRAM_FILE,
        ] {
            let descriptor = SecurityDescriptor::parse(text).unwrap();
            assert!(
                !descriptor.owner().unwrap().is_invalid() && !descriptor.dacl().unwrap().is_null()
            );
        }
        assert!(SecurityDescriptor::parse("nonsense").is_err());
    }

    /// Makes the user who runs the tests the owner, which is not SYSTEM and not the group of administrators.
    fn give_to_own_user(path: &Path) {
        let token = process_token_for_tests();
        let mut buffer = [0_u64; 64];
        let size = size_of_val(&buffer) as u32;
        // SAFETY: The token is valid, the buffer has the given size and the alignment of TOKEN_USER.
        unsafe {
            GetTokenInformation(
                raw(&token),
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                size,
                &mut 0,
            )
        }
        .unwrap();
        // SAFETY: Windows filled the buffer with a TOKEN_USER, whose SID points into the buffer.
        let user = unsafe { buffer.as_ptr().cast::<TOKEN_USER>().read() }
            .User
            .Sid;
        let object = open_itself(path, WRITE_OWNER.0).unwrap();
        // SAFETY: The handle was opened for this and the SID is valid while the buffer lives.
        let result = unsafe {
            SetSecurityInfo(
                raw(&object),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(user),
                None,
                None,
                None,
            )
        };
        result.ok().unwrap();
    }

    fn process_token_for_tests() -> OwnedHandle {
        let mut token = HANDLE::default();
        // SAFETY: The process handle is always valid, `token` is for the result.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
        // SAFETY: The handle is new and nobody else has it.
        unsafe { own(token) }
    }

    #[test]
    fn foreign_folders_are_moved_away() {
        // As if an ordinary user had made them. With administrator rights Windows would make the administrators the owner.
        let folder = TempFolder::new();
        let planted = folder.path().join("data");
        fs::create_dir(&planted).unwrap();
        fs::write(planted.join("config.json"), "planted").unwrap();
        for path in [planted.clone(), planted.join("config.json")] {
            give_to_own_user(&path);
        }
        assert!(
            !SecurityDescriptor::of(&open_itself(&planted, READ_CONTROL.0).unwrap())
                .unwrap()
                .belongs_to_system()
                .unwrap()
        );
        assert!(!content_belongs_to_system(&planted).unwrap());
    }

    #[test]
    fn our_own_rights_are_recognised() {
        let folder = TempFolder::new();
        let path = folder.path().join("data");
        // The owner is whoever runs the tests, and needs access to delete the folder again.
        let rights = DATA_FOLDER.replace("O:BAG:SY", "") + "(A;OICI;FA;;;OW)";
        let descriptor = SecurityDescriptor::parse(&rights).unwrap();
        // SAFETY: The name and the attributes are valid for the call.
        unsafe { CreateDirectoryW(&wide(&path), Some(&descriptor.attributes())) }.unwrap();
        let current = SecurityDescriptor::of(&open_itself(&path, READ_CONTROL.0).unwrap()).unwrap();
        assert!(current
            .to_text()
            .unwrap()
            .ends_with(&descriptor.to_text().unwrap()));
        let other =
            SecurityDescriptor::of(&open_itself(folder.path(), READ_CONTROL.0).unwrap()).unwrap();
        assert!(!other
            .to_text()
            .unwrap()
            .ends_with(&descriptor.to_text().unwrap()));
    }

    #[test]
    fn links_are_moved_away() {
        let folder = TempFolder::new();
        let (target, link) = (folder.path().join("elsewhere"), folder.path().join("data"));
        fs::create_dir(&target).unwrap();
        // Junctions need no privilege, but the standard library cannot make them.
        let cmd = paths::system_folder().join("cmd.exe");
        let line = format!(
            "\"{}\" /d /c mklink /J \"{}\" \"{}\"",
            cmd.display(),
            link.display(),
            target.display()
        );
        let mklink = crate::win::process::start_like_this(&cmd, &line).unwrap();
        assert_eq!(mklink.wait(std::time::Duration::from_secs(20)), Some(0));
        // Rights that whoever runs the tests can give.
        prepare_folder(&link, "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)").unwrap();
        assert!(
            !is_link(&open_itself(&link, 0).unwrap()).unwrap(),
            "a new folder in its place"
        );
        assert!(target.is_dir(), "what it pointed to is left alone");
        let moved = fs::read_dir(folder.path()).unwrap().filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("data.untrusted-")
        });
        assert_eq!(moved.count(), 1);
    }

    #[test]
    fn opened_folders_cannot_be_replaced() {
        let folder = TempFolder::new();
        let path = folder.path().join("data");
        fs::create_dir(&path).unwrap();
        let opened = open_itself(&path, READ_CONTROL.0).unwrap();
        assert!(fs::rename(&path, folder.path().join("moved")).is_err());
        drop(opened);
        fs::rename(&path, folder.path().join("moved")).unwrap();
    }

    #[test]
    fn system_files_are_recognised() {
        // Belongs to TrustedInstaller, SYSTEM or the administrators, depending on the file. The root of ProgramData is SYSTEM's.
        let program_data = paths::data_folder().unwrap();
        let root = open_itself(program_data.parent().unwrap(), READ_CONTROL.0).unwrap();
        assert!(SecurityDescriptor::of(&root)
            .unwrap()
            .belongs_to_system()
            .unwrap());
    }

    #[test]
    fn links_are_recognised() {
        let folder = TempFolder::new();
        let (target, link) = (folder.path().join("target"), folder.path().join("link"));
        fs::create_dir(&target).unwrap();
        // Symbolic links need a privilege. Junctions do not, but the standard library cannot create them.
        if std::os::windows::fs::symlink_dir(&target, &link).is_ok() {
            assert!(is_link(&open_itself(&link, 0).unwrap()).unwrap());
        }
        assert!(!is_link(&open_itself(&target, 0).unwrap()).unwrap());
    }
}
