// SPDX-License-Identifier: GPL-3.0-or-later
//! Files and directories only their owner may use, on Windows: what mode 0700 and the owner and
//! mode checks are on Unix. A private directory gets one entry in its access list, full control
//! for the user this process runs as, inherited by what is created in it, and none from the
//! directory above. A directory or file is trusted when the user (or the owner the user's new
//! files get, the Administrators group in an elevated run) owns it and nobody but the user, the
//! owner, `SYSTEM` and the Administrators group may write to it: the last two can change any
//! access list anyway.

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_ALL, GENERIC_WRITE, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT, SE_KERNEL_OBJECT, SE_OBJECT_TYPE,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetLengthSid,
    GetTokenInformation, INHERIT_ONLY_ACE, InitializeAcl, InitializeSecurityDescriptor,
    IsWellKnownSid, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_OWNER,
    TOKEN_QUERY, TOKEN_USER, TokenOwner, TokenUser, WinAuthenticatedUserSid,
    WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid, WinWorldSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, DELETE, FILE_ALL_ACCESS, FILE_APPEND_DATA, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_DATA, READ_CONTROL,
    WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `ACCESS_ALLOWED_ACE_TYPE`, from a module of `windows-sys` this crate does not otherwise need.
const ACCESS_ALLOWED: u8 = 0;

/// `SECURITY_DESCRIPTOR_REVISION`, likewise.
const DESCRIPTOR_REVISION: u32 = 1;

/// The rights that let an account change what a directory or file holds, or who may.
const WRITES: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Gives `path` an access list of one entry: full control for this user, inherited by what is
/// created under it, nothing inherited from above.
pub(crate) fn restrict(path: &Path) -> io::Result<()> {
    let token = Token::current()?;
    set_access(path, &[token.user()])
}

/// Makes the directory `path` with the access list [`restrict`] gives, from its creation: no
/// other process ever sees it with the list it would inherit from the directory above, which
/// may let other accounts write. An existing `path` is an `AlreadyExists` error.
pub(crate) fn create_dir(path: &Path) -> io::Result<()> {
    let token = Token::current()?;
    let mut acl = access_list(&[token.user()])?;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let wide = wide(path);
    // SAFETY: the descriptor, the list it points to and the path all outlive the calls.
    unsafe {
        let sd = (&raw mut descriptor).cast();
        if InitializeSecurityDescriptor(sd, DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorDacl(sd, 1, acl.as_mut_ptr().cast(), 0) == 0
            || SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        if CreateDirectoryW(wide.as_ptr(), &attributes) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Runs `create` with security attributes that give this user full control of the object it
/// creates and nobody else any access, as a named pipe of this user's needs. The pointer is a
/// `SECURITY_ATTRIBUTES`, valid for the call only.
pub(crate) fn owner_only_attributes<R>(
    create: impl FnOnce(*mut std::ffi::c_void) -> R,
) -> io::Result<R> {
    let token = Token::current()?;
    let mut acl = access_list(&[token.user()])?;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let sd = (&raw mut descriptor).cast();
    // SAFETY: the descriptor and the list it points to both outlive `create`.
    unsafe {
        if InitializeSecurityDescriptor(sd, DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorDacl(sd, 1, acl.as_mut_ptr().cast(), 0) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    Ok(create((&raw mut attributes).cast()))
}

/// This user's SID, written as `S-1-5-...`.
pub(crate) fn user_sid() -> io::Result<String> {
    Ok(sid_text(Token::current()?.user()))
}

/// Lets every account write to `path`, besides this user: what a test refuses.
#[cfg(test)]
pub(crate) fn open_to_everyone(path: &Path) {
    use windows_sys::Win32::Security::{CreateWellKnownSid, SECURITY_MAX_SID_SIZE};
    let mut world = vec![0u64; (SECURITY_MAX_SID_SIZE as usize).div_ceil(8)];
    let mut size = (world.len() * 8) as u32;
    // SAFETY: the buffer is big enough for any SID and outlives its use.
    let made = unsafe {
        CreateWellKnownSid(
            WinWorldSid,
            null_mut(),
            world.as_mut_ptr().cast(),
            &mut size,
        )
    };
    assert_ne!(made, 0);
    let token = Token::current().unwrap();
    set_access(path, &[token.user(), world.as_mut_ptr().cast()]).unwrap();
}

/// Refuses `path` unless it is this user's and nobody else may write to it ([the module](self)).
/// A link is judged as itself, never followed.
pub(crate) fn check(path: &Path) -> io::Result<()> {
    check_open(&open(path)?, path)
}

/// Refuses `path` unless it is this user's and no group of every account (`Everyone`,
/// `Authenticated Users`, `Users`) may write to it: what a mode without the `o+w` bit is on
/// Unix, for a directory others may share by design.
pub(crate) fn check_not_public(path: &Path) -> io::Result<()> {
    judged(&open(path)?, path, Writers::Public, SE_FILE_OBJECT)
}

/// [`check`] for a file already open, named `path` in the refusal.
pub(crate) fn check_open(file: &File, path: &Path) -> io::Result<()> {
    judged(file, path, Writers::Others, SE_FILE_OBJECT)
}

/// [`check`] for the client end of a named pipe, whose access list is read as a kernel object's.
pub(crate) fn check_pipe(pipe: &File, name: &Path) -> io::Result<()> {
    judged(pipe, name, Writers::Others, SE_KERNEL_OBJECT)
}

/// Who may not write to what is checked.
#[derive(Clone, Copy)]
enum Writers {
    /// Anyone but the trusted accounts.
    Others,
    /// The groups every account belongs to.
    Public,
}

fn open(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn judged(file: &File, path: &Path, writers: Writers, kind: SE_OBJECT_TYPE) -> io::Result<()> {
    let token = Token::current()?;
    let (mut owner, mut dacl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // SAFETY: the out pointers outlive the call; the descriptor it allocates holds `owner` and
    // `dacl` and is freed once they are no longer read.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            kind,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let judged = judge(owner, dacl, &token, path, writers);
    // SAFETY: allocated by `GetSecurityInfo` above, and read no more.
    unsafe { LocalFree(descriptor) };
    judged
}

fn judge(
    owner: PSID,
    dacl: *mut ACL,
    token: &Token,
    path: &Path,
    writers: Writers,
) -> io::Result<()> {
    let refuse = |what: String| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} {what}, and this controller runs as {}; it has to be this user's, and \
                 writable by nobody else",
                path.display(),
                sid_text(token.user())
            ),
        ))
    };
    if !token.is_own(owner) {
        return refuse(format!("is owned by {}", sid_text(owner)));
    }
    if dacl.is_null() {
        return refuse("has no access list, so anyone may write to it".into());
    }
    // SAFETY: `dacl` is the list `GetSecurityInfo` returned; each entry `GetAce` gives starts
    // with its header, and an allowing entry is an `ACCESS_ALLOWED_ACE` with its SID inline.
    unsafe {
        for index in 0..u32::from((*dacl).AceCount) {
            let mut ace = null_mut();
            if GetAce(dacl, index, &mut ace) == 0 {
                return Err(io::Error::last_os_error());
            }
            let header = &*ace.cast::<ACE_HEADER>();
            if header.AceType != ACCESS_ALLOWED || header.AceFlags & INHERIT_ONLY_ACE as u8 != 0 {
                continue;
            }
            let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
            let sid: PSID = (&raw mut (*allowed).SidStart).cast();
            let barred = match writers {
                Writers::Others => !token.is_trusted(sid),
                Writers::Public => [WinWorldSid, WinAuthenticatedUserSid, WinBuiltinUsersSid]
                    .into_iter()
                    .any(|kind| IsWellKnownSid(sid, kind) != 0),
            };
            if (*allowed).Mask & WRITES != 0 && barred {
                return refuse(format!("may be written by {}", sid_text(sid)));
            }
        }
    }
    Ok(())
}

/// How many entries the access list of `path` has.
#[cfg(test)]
pub(crate) fn entries(path: &Path) -> u16 {
    let file = open(path).unwrap();
    let (mut dacl, mut descriptor) = (null_mut::<ACL>(), null_mut());
    // SAFETY: as in `judged`; the count is read before the descriptor is freed.
    unsafe {
        let status = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        );
        assert_eq!(status, 0);
        let count = (*dacl).AceCount;
        LocalFree(descriptor);
        count
    }
}

/// Sets the access list of `path` to full control for each of `sids`, inherited below it and
/// not from above.
fn set_access(path: &Path, sids: &[PSID]) -> io::Result<()> {
    let mut acl = access_list(sids)?;
    let wide = wide(path);
    // SAFETY: `acl` holds a list `access_list` built and outlives the call; `wide` is the path,
    // ended by a NUL.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl.as_mut_ptr().cast(),
            null(),
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

/// An access list of one entry per SID, full control inherited by what is created under it, in
/// a buffer sized for its header and its entries.
fn access_list(sids: &[PSID]) -> io::Result<Vec<u64>> {
    // SAFETY: every SID is valid, and the list is built in `buffer`, which is sized for it.
    unsafe {
        let size = size_of::<ACL>()
            + sids
                .iter()
                .map(|sid| size_of::<ACCESS_ALLOWED_ACE>() + GetLengthSid(*sid) as usize)
                .sum::<usize>();
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let acl = buffer.as_mut_ptr().cast::<ACL>();
        if InitializeAcl(acl, (buffer.len() * 8) as u32, ACL_REVISION) == 0 {
            return Err(io::Error::last_os_error());
        }
        for sid in sids {
            let inherit = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
            if AddAccessAllowedAceEx(acl, ACL_REVISION, inherit, FILE_ALL_ACCESS, *sid) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(buffer)
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// `sid` written as `S-1-5-...`.
fn sid_text(sid: PSID) -> String {
    let mut text = null_mut();
    // SAFETY: the string `ConvertSidToStringSidW` allocates is NUL-ended, read once and freed.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return "an unknown account".into();
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let shown = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        shown
    }
}

/// What the process's token says of its user and of the owner its new objects get.
struct Token {
    user: Vec<u64>,
    owner: Vec<u64>,
}

impl Token {
    fn current() -> io::Result<Self> {
        let mut handle: HANDLE = null_mut();
        // SAFETY: the pseudo handle of the current process needs no closing; the token opened
        // is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let read = |class| -> io::Result<Vec<u64>> {
            let mut needed = 0;
            // SAFETY: the first call only reports the size; the second fills a buffer of it,
            // aligned for the structure the class names.
            unsafe {
                GetTokenInformation(handle, class, null_mut(), 0, &mut needed);
                let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
                let ok = GetTokenInformation(
                    handle,
                    class,
                    buffer.as_mut_ptr().cast(),
                    needed,
                    &mut needed,
                );
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(buffer)
            }
        };
        let token = read(TokenUser).and_then(|user| {
            Ok(Self {
                user,
                owner: read(TokenOwner)?,
            })
        });
        // SAFETY: the token handle opened above.
        unsafe { CloseHandle(handle) };
        token
    }

    fn user(&self) -> PSID {
        // SAFETY: the buffer holds the `TOKEN_USER` the token returned.
        unsafe { (*self.user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn owner(&self) -> PSID {
        // SAFETY: the buffer holds the `TOKEN_OWNER` the token returned.
        unsafe { (*self.owner.as_ptr().cast::<TOKEN_OWNER>()).Owner }
    }

    fn is_own(&self, sid: PSID) -> bool {
        // SAFETY: both SIDs are valid for the call.
        !sid.is_null()
            && unsafe { EqualSid(sid, self.user()) != 0 || EqualSid(sid, self.owner()) != 0 }
    }

    fn is_trusted(&self, sid: PSID) -> bool {
        // SAFETY: as above.
        self.is_own(sid)
            || unsafe {
                IsWellKnownSid(sid, WinLocalSystemSid) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
            }
    }
}

#[cfg(test)]
mod tests;
