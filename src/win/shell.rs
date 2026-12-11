use std::ffi::OsStr;
use std::io;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use super::{Guid, Handle, from_wide, wide};

pub const PROGRAM_DATA: Guid = Guid::new(0x62ab5d82, 0xfdc1, 0x4dc3, 0xa9dd070d1d495d97);
pub const PROGRAM_FILES: Guid = Guid::new(0x905e63b6, 0xc1bf, 0x494e, 0xb29c65b732d3d21a);
pub const PROGRAM_FILES_X86: Guid = Guid::new(0x7c5a40ef, 0xa0fb, 0x4bfc, 0x874ac0f2e0b9fa8e);
pub const PROGRAMS_USER: Guid = Guid::new(0x5cd7aee2, 0x2219, 0x4a67, 0xb85d6c9ce15660cb);
pub const LOCAL_DATA: Guid = Guid::new(0xf1b32785, 0x6fba, 0x4fcf, 0x9d557b8e7f157091);
pub const ROAMING_DATA: Guid = Guid::new(0x3eb685db, 0x65f9, 0x4cf6, 0xa03ae3ef65729f3d);
pub const LOW_DATA: Guid = Guid::new(0xa520a1a4, 0x1780, 0x4ff6, 0xbd18167343c5af16);
pub const WINDOWS: Guid = Guid::new(0xf38bf404, 0x1d43, 0x42f2, 0x930567de0b28fc23);
pub const USER_PROFILES: Guid = Guid::new(0x0762d272, 0xc50a, 0x4bb0, 0xa382697dcd729b80);
pub const DESKTOP: Guid = Guid::new(0xb4bfcc3a, 0xdb2c, 0x424c, 0xb0297fe99a87c641);
pub const PUBLIC_DESKTOP: Guid = Guid::new(0xc4aa340d, 0xf20f, 0x4863, 0xafeff87ef2e6ba25);
pub const START_MENU_APPS: Guid = Guid::new(0xa77f5d77, 0x2e2b, 0x44c3, 0xa6a2aba601054a51);
pub const COMMON_START_MENU_APPS: Guid = Guid::new(0x0139d44e, 0x6afe, 0x49f2, 0x86903dafcae6ffb8);
const FILE_OPERATION_CLASS: Guid = Guid::new(0x3ad05575, 0x8857, 0x4850, 0x927711b85bdb8e09);
const FILE_OPERATION_IID: Guid = Guid::new(0x947aab5f, 0x0a5c, 0x4c13, 0xb4d64bf7836fc9f8);
const SHELL_ITEM_IID: Guid = Guid::new(0x43826d1e, 0xe718, 0x42ee, 0xbc55a1e261c37bfe);
const LINK_CLASS: Guid = Guid::new(0x00021401, 0, 0, 0xc000000000000046);
const LINK_IID: Guid = Guid::new(0x000214f9, 0, 0, 0xc000000000000046);
const PERSIST_FILE_IID: Guid = Guid::new(0x0000010b, 0, 0, 0xc000000000000046);
const IMAGE_FACTORY_IID: Guid = Guid::new(0xbcc18b79, 0xba16, 0x442f, 0x80c48a59c30c463b);

#[repr(C)]
struct ExecuteInfo {
    size: u32,
    mask: u32,
    window: Handle,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: Handle,
    id_list: Handle,
    class: *const u16,
    class_key: Handle,
    hot_key: u32,
    icon_or_monitor: Handle,
    process: Handle,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        id: *const Guid,
        flags: u32,
        user: Handle,
        result: *mut *mut u16,
    ) -> i32;
    fn ShellExecuteExW(info: *mut ExecuteInfo) -> i32;
    fn SHCreateItemFromParsingName(
        path: *const u16,
        context: Handle,
        iid: *const Guid,
        result: *mut Handle,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(ptr: Handle);
    fn CoInitializeEx(reserved: Handle, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: Handle,
        context: u32,
        iid: *const Guid,
        result: *mut Handle,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn lstrlenW(value: *const u16) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
}

fn check(result: i32) -> io::Result<()> {
    if result >= 0 {
        return Ok(());
    }
    let code = result as u32;
    let win32 = if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    Err(io::Error::from_raw_os_error(win32 as i32))
}

pub fn known_folder(id: &Guid) -> Option<PathBuf> {
    let mut pointer = null_mut();
    // The shell allocates an optional null-terminated path even on some failures.
    unsafe {
        let result = SHGetKnownFolderPath(id, 0x4000, null_mut(), &mut pointer);
        let path = if result >= 0 && !pointer.is_null() {
            let length = lstrlenW(pointer) as usize;
            Some(PathBuf::from(from_wide(std::slice::from_raw_parts(
                pointer, length,
            ))))
        } else {
            None
        };
        CoTaskMemFree(pointer.cast());
        path
    }
}

struct Apartment;

impl Apartment {
    fn new() -> io::Result<Self> {
        // The caller owns this COM initialization on its current thread.
        check(unsafe { CoInitializeEx(null_mut(), 2 | 4) })?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn open_settings() -> io::Result<()> {
    let _apartment = Apartment::new()?;
    execute(OsStr::new("ms-settings:appsfeatures"), "", None, false).map(|_| ())
}

pub fn uninstall(executable: &Path, parameters: &str) -> io::Result<u32> {
    let _apartment = Apartment::new()?;
    let process = execute(
        executable.as_os_str(),
        parameters,
        executable.parent(),
        true,
    )?
    .ok_or_else(|| io::Error::other("Windows did not return an uninstaller process"))?;
    use std::os::windows::io::AsRawHandle;
    let process = process.as_raw_handle();
    // The owned process handle remains valid throughout the wait and exit-code query.
    unsafe {
        let mut code = 0;
        if WaitForSingleObject(process, u32::MAX) != 0
            || GetExitCodeProcess(process, &mut code) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }
}

fn execute(
    file: &OsStr,
    parameters: &str,
    directory: Option<&Path>,
    wait: bool,
) -> io::Result<Option<std::os::windows::io::OwnedHandle>> {
    let file = wide(file);
    let parameters = wide(parameters);
    let directory = directory.map(wide);
    // Zero initializes all optional ShellExecuteExW fields.
    let mut info: ExecuteInfo = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<ExecuteInfo>() as u32;
    info.mask = 0x0400 | 0x0100;
    if wait {
        info.mask |= 0x0040;
    }
    info.file = file.as_ptr();
    info.parameters = parameters.as_ptr();
    info.directory = directory.as_ref().map_or(null(), |path| path.as_ptr());
    info.show = 1;
    // All buffers live until ShellExecuteExW returns.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((!info.process.is_null()).then(|| {
        // SEE_MASK_NOCLOSEPROCESS transfers ownership to this caller.
        unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(info.process) }
    }))
}

type Release = unsafe extern "system" fn(Handle) -> u32;

struct Interface(Handle);

impl Interface {
    fn create(class: &Guid, iid: &Guid) -> io::Result<Self> {
        let mut pointer = null_mut();
        // A successful COM creation returns an owned reference of the requested interface.
        check(unsafe { CoCreateInstance(class, null_mut(), 1, iid, &mut pointer) })?;
        Ok(Self(pointer))
    }
}

impl Drop for Interface {
    fn drop(&mut self) {
        // Each interface starts with an IUnknown vtable, with Release at index two.
        unsafe {
            let table = *self.0.cast::<*const [usize; 3]>();
            let release: Release = std::mem::transmute((*table)[2]);
            release(self.0);
        }
    }
}

#[repr(C)]
struct FileOperation {
    unknown_and_advise: [usize; 5],
    set_flags: unsafe extern "system" fn(Handle, u32) -> i32,
    progress_and_properties: [usize; 3],
    set_owner: unsafe extern "system" fn(Handle, Handle) -> i32,
    apply_rename_move_copy: [usize; 8],
    delete_item: unsafe extern "system" fn(Handle, Handle, Handle) -> i32,
    delete_items_and_new_item: [usize; 2],
    perform: unsafe extern "system" fn(Handle) -> i32,
    was_aborted: unsafe extern "system" fn(Handle, *mut i32) -> i32,
}

pub fn recycle(path: &Path, owner: usize) -> io::Result<()> {
    let path = wide(path);
    let _apartment = Apartment::new()?;
    // The requested IIDs fix the vtable layouts. Each successful call owns one reference.
    unsafe {
        let operation = Interface::create(&FILE_OPERATION_CLASS, &FILE_OPERATION_IID)?;
        let table = &**operation.0.cast::<*const FileOperation>();
        let mut item = null_mut();
        check(SHCreateItemFromParsingName(
            path.as_ptr(),
            null_mut(),
            &SHELL_ITEM_IID,
            &mut item,
        ))?;
        let item = Interface(item);
        check((table.set_owner)(operation.0, owner as Handle))?;
        // Ask the shell to recycle and keep its permanent-deletion warning available.
        check((table.set_flags)(
            operation.0,
            0x0008_0000 | 0x4000 | 0x0040 | 0x0010,
        ))?;
        check((table.delete_item)(operation.0, item.0, null_mut()))?;
        check((table.perform)(operation.0))?;
        let mut aborted = 0;
        check((table.was_aborted)(operation.0, &mut aborted))?;
        if aborted != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Windows canceled the file operation",
            ));
        }
    }
    Ok(())
}

type Query = unsafe extern "system" fn(Handle, *const Guid, *mut Handle) -> i32;
type Load = unsafe extern "system" fn(Handle, *const u16, u32) -> i32;
type GetPath = unsafe extern "system" fn(Handle, *mut u16, i32, Handle, u32) -> i32;
type GetIconLocation = unsafe extern "system" fn(Handle, *mut u16, i32, *mut i32) -> i32;

pub fn shortcut_target(path: &Path) -> io::Result<Option<PathBuf>> {
    read_shortcut(path, false).map(|shortcut| shortcut.target)
}

#[derive(Clone)]
pub struct Shortcut {
    pub target: Option<PathBuf>,
    pub icon: Option<(PathBuf, i32)>,
}

pub fn read_shortcut(path: &Path, read_icon: bool) -> io::Result<Shortcut> {
    let _apartment = Apartment::new()?;
    let link = Interface::create(&LINK_CLASS, &LINK_IID)?;
    let mut target = vec![0; 32768];
    let mut icon = None;
    // IPersistFile loads the link read-only. SLGP_RAWPATH reads the stored path without Resolve.
    unsafe {
        let link_table = &**link.0.cast::<*const [usize; 17]>();
        let query: Query = std::mem::transmute(link_table[0]);
        let get_path: GetPath = std::mem::transmute(link_table[3]);
        let mut file = null_mut();
        check(query(link.0, &PERSIST_FILE_IID, &mut file))?;
        let file = Interface(file);
        let file_table = &**file.0.cast::<*const [usize; 6]>();
        let load: Load = std::mem::transmute(file_table[5]);
        check(load(file.0, wide(path).as_ptr(), 0))?;
        if read_icon {
            let get_icon: GetIconLocation = std::mem::transmute(link_table[16]);
            let mut icon_path = vec![0; 32768];
            let mut index = 0;
            if get_icon(
                link.0,
                icon_path.as_mut_ptr(),
                icon_path.len() as i32,
                &mut index,
            ) == 0
                && icon_path[0] != 0
            {
                icon = Some((
                    PathBuf::from(super::expand_environment(&from_wide(&icon_path))?),
                    index,
                ));
            }
        }
        check(get_path(
            link.0,
            target.as_mut_ptr(),
            target.len() as i32,
            null_mut(),
            4,
        ))?;
    }
    let target = if target[0] == 0 {
        None
    } else {
        Some(PathBuf::from(super::expand_environment(&from_wide(
            &target,
        ))?))
    };
    Ok(Shortcut { target, icon })
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Size {
    width: i32,
    height: i32,
}

type GetImage = unsafe extern "system" fn(Handle, Size, u32, *mut Handle) -> i32;

pub(super) fn app_bitmap(app_id: &str, size: i32) -> io::Result<Handle> {
    let _apartment = Apartment::new()?;
    let path = wide(format!(r"shell:AppsFolder\{app_id}"));
    let mut item = null_mut();
    // The ID comes from the installed app catalog. Only the icon is requested.
    unsafe {
        check(SHCreateItemFromParsingName(
            path.as_ptr(),
            null_mut(),
            &IMAGE_FACTORY_IID,
            &mut item,
        ))?;
        let item = Interface(item);
        let table = &**item.0.cast::<*const [usize; 4]>();
        let get_image: GetImage = std::mem::transmute(table[3]);
        let mut image = null_mut();
        let requested = Size {
            width: size,
            height: size,
        };
        let result = get_image(item.0, requested, 0x0104, &mut image);
        if result >= 0 && !image.is_null() {
            return Ok(image);
        }
        image = null_mut();
        check(get_image(item.0, requested, 0x0000, &mut image))?;
        Ok(image)
    }
}
