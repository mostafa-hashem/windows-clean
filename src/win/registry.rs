use std::ffi::OsString;
use std::io;
use std::ptr::null_mut;

use super::{Handle, expand_environment, from_wide, wide};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Hive {
    Machine,
    User,
}

impl Hive {
    fn handle(self) -> Handle {
        let id = match self {
            Self::Machine => 0x8000_0002_u32,
            Self::User => 0x8000_0001_u32,
        };
        id as i32 as isize as Handle
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum View {
    Native64,
    Wow32,
}

impl View {
    fn access(self) -> u32 {
        match self {
            Self::Native64 => 0x0100,
            Self::Wow32 => 0x0200,
        }
    }
}

const KEY_READ: u32 = 0x20019;
const NOT_FOUND: i32 = 2;
const MORE_DATA: i32 = 234;
const NO_MORE_ITEMS: i32 = 259;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: Handle,
        subkey: *const u16,
        options: u32,
        access: u32,
        result: *mut Handle,
    ) -> i32;
    fn RegQueryInfoKeyW(
        key: Handle,
        class: *mut u16,
        class_length: *mut u32,
        reserved: *mut u32,
        subkeys: *mut u32,
        max_subkey_length: *mut u32,
        max_class_length: *mut u32,
        values: *mut u32,
        max_value_name_length: *mut u32,
        max_value_length: *mut u32,
        security_length: *mut u32,
        last_write: *mut u64,
    ) -> i32;
    fn RegDeleteKeyExW(key: Handle, subkey: *const u16, access: u32, reserved: u32) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
    fn RegEnumKeyExW(
        key: Handle,
        index: u32,
        name: *mut u16,
        length: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_length: *mut u32,
        last_write: *mut u64,
    ) -> i32;
    fn RegQueryValueExW(
        key: Handle,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
}

pub struct Key(Handle);

impl Key {
    pub fn open(hive: Hive, view: View, path: &str) -> io::Result<Option<Self>> {
        Self::open_from(hive.handle(), view, path, 0)
    }

    fn open_from(parent: Handle, view: View, path: &str, options: u32) -> io::Result<Option<Self>> {
        let mut handle = null_mut();
        // Predefined handles are borrowed; RegOpenKeyExW returns a separately owned key.
        match unsafe {
            RegOpenKeyExW(
                parent,
                wide(path).as_ptr(),
                options,
                KEY_READ | view.access(),
                &mut handle,
            )
        } {
            0 => Ok(Some(Self(handle))),
            NOT_FOUND => Ok(None),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    fn plain_child(&self, name: &str) -> io::Result<Option<Self>> {
        // OPEN_LINK exposes registry symbolic links as keys so they never become traversal roots.
        const OPEN_LINK: u32 = 0x0008;
        let child = Self::open_from(self.0, View::Native64, name, OPEN_LINK)?;
        Ok(child.filter(|key| key.value("SymbolicLinkValue").is_none()))
    }

    fn leaf_stamp(&self) -> io::Result<Option<u64>> {
        let mut stamp = 0;
        let mut subkeys = 0;
        // Only the subkey count and last-write timestamp are requested.
        let result = unsafe {
            RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut subkeys,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut stamp,
            )
        };
        match result {
            0 => Ok((subkeys == 0).then_some(stamp)),
            NOT_FOUND => Ok(None),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    pub fn children(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut name = [0; 256];
            let mut length = name.len() as u32;
            // Registry subkey names are limited to 255 UTF-16 units.
            match unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            } {
                0 => names.push(
                    from_wide(&name[..length as usize])
                        .to_string_lossy()
                        .into_owned(),
                ),
                NO_MORE_ITEMS => return Ok(names),
                code => return Err(io::Error::from_raw_os_error(code)),
            }
        }
        unreachable!()
    }

    pub fn string(&self, name: &str) -> Option<OsString> {
        let (kind, data, byte_count) = self.value(name)?;
        if byte_count % 2 != 0 || !matches!(kind, 1 | 2) {
            return None;
        }
        let value = from_wide(&data[..byte_count as usize / 2]);
        if kind == 2 {
            return expand_environment(&value).ok();
        }
        Some(value)
    }

    pub fn dword(&self, name: &str) -> Option<u32> {
        let (kind, data, byte_count) = self.value(name)?;
        (kind == 4 && byte_count == 4).then(|| u32::from(data[0]) | (u32::from(data[1]) << 16))
    }

    fn value(&self, name: &str) -> Option<(u32, Vec<u16>, u32)> {
        let name = wide(name);
        let mut kind = 0;
        let mut size = 0;
        // RegQueryValueExW returns a byte count and may omit the string terminator.
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null_mut(),
                &mut kind,
                null_mut(),
                &mut size,
            )
        };
        if !matches!(result, 0 | MORE_DATA) || size > 128 * 1024 {
            return None;
        }
        let mut data = vec![0_u16; (size as usize).div_ceil(2) + 1];
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null_mut(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (result == 0).then_some((kind, data, size))
    }
}

fn user_software_vendor(vendor: &str) -> io::Result<Option<Key>> {
    let Some(software) = Key::open(Hive::User, View::Native64, "Software")? else {
        return Ok(None);
    };
    software.plain_child(vendor)
}

pub fn user_settings_stamp(vendor: &str, app: &str) -> io::Result<Option<u64>> {
    let Some(vendor) = user_software_vendor(vendor)? else {
        return Ok(None);
    };
    let Some(app) = vendor.plain_child(app)? else {
        return Ok(None);
    };
    app.leaf_stamp()
}

pub fn delete_user_settings_leaf(vendor: &str, app: &str, expected: u64) -> io::Result<()> {
    let changed = || io::Error::other("The registry setting changed after review");
    let vendor = user_software_vendor(vendor)?.ok_or_else(changed)?;
    let key = vendor.plain_child(app)?.ok_or_else(changed)?;
    if key.leaf_stamp()? != Some(expected) {
        return Err(changed());
    }
    // Non-recursive deletion fails if the key has gained any children.
    let result =
        unsafe { RegDeleteKeyExW(vendor.0, wide(app).as_ptr(), View::Native64.access(), 0) };
    match result {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // Only successfully opened, owned keys construct Key.
        unsafe { RegCloseKey(self.0) };
    }
}
