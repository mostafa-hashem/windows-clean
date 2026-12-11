use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use super::{Handle, from_wide, shell, wide};

const BRAND_RESOURCE: usize = 101;
const DRAW_NORMAL: u32 = 3;

#[repr(C)]
struct Bitmap {
    kind: i32,
    width: i32,
    height: i32,
    bytes_per_row: i32,
    planes: u16,
    bits_per_pixel: u16,
    pixels: Handle,
}

#[repr(C)]
struct IconInfo {
    icon: i32,
    x: u32,
    y: u32,
    mask: Handle,
    color: Handle,
}

#[repr(C)]
struct GdiPlusInput {
    version: u32,
    callback: Handle,
    suppress_thread: i32,
    suppress_codecs: i32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module: *const u16) -> Handle;
}

#[link(name = "msi")]
unsafe extern "system" {
    fn MsiGetProductInfoW(
        product: *const u16,
        property: *const u16,
        value: *mut u16,
        size: *mut u32,
    ) -> u32;
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, unused: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, unused: u32, length: u32, data: Handle) -> i32;
    fn VerQueryValueW(
        data: *const u32,
        key: *const u16,
        result: *mut Handle,
        units: *mut u32,
    ) -> i32;
}

pub fn installer_icon(product: &str) -> Option<String> {
    let mut property = vec![0; 32768];
    let mut size = property.len() as u32;
    // This Windows Installer query reads metadata and never invokes installer actions.
    let result = unsafe {
        MsiGetProductInfoW(
            wide(product).as_ptr(),
            wide("ProductIcon").as_ptr(),
            property.as_mut_ptr(),
            &mut size,
        )
    };
    (result == 0 && size != 0).then(|| from_wide(&property).to_string_lossy().into_owned())
}

pub fn executable_labels(file: &Path) -> Vec<String> {
    let file = wide(file);
    let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), null_mut()) };
    if size == 0 || size > 256 * 1024 {
        return Vec::new();
    }
    let mut bytes = vec![0_u32; (size as usize).div_ceil(4)];
    // The aligned allocation owns the version data for the entire lifetime of its queried slices.
    if unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, bytes.as_mut_ptr().cast()) } == 0 {
        return Vec::new();
    }
    let data = bytes.as_slice();
    let translations = version_value(data, r"\VarFileInfo\Translation", 1)
        .map(|units| {
            units
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[language, code_page]| (language, code_page))
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| vec![(0x0409, 1200)]);
    translations
        .into_iter()
        .flat_map(|(language, code_page)| {
            ["FileDescription", "ProductName"]
                .into_iter()
                .filter_map(move |name| {
                    version_value(
                        data,
                        &format!(r"\StringFileInfo\{language:04x}{code_page:04x}\{name}"),
                        2,
                    )
                    .map(|units| from_wide(units).to_string_lossy().into_owned())
                })
        })
        .collect()
}

fn version_value<'a>(data: &'a [u32], path: &str, unit_bytes: usize) -> Option<&'a [u16]> {
    let mut address = null_mut();
    let mut count = 0;
    if unsafe { VerQueryValueW(data.as_ptr(), wide(path).as_ptr(), &mut address, &mut count) } == 0
    {
        return None;
    }
    let start = data.as_ptr() as usize;
    let at = address as usize;
    let length = count as usize * unit_bytes;
    if at < start
        || at.checked_add(length)? > start + std::mem::size_of_val(data)
        || !at.is_multiple_of(2)
    {
        return None;
    }
    // The returned range belongs to data and is aligned for UTF-16.
    Some(unsafe { std::slice::from_raw_parts(address.cast(), length / 2) })
}

#[link(name = "user32")]
unsafe extern "system" {
    fn LoadImageW(
        module: Handle,
        name: *const u16,
        kind: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> Handle;
    fn DrawIconEx(
        dc: Handle,
        x: i32,
        y: i32,
        icon: Handle,
        cx: i32,
        cy: i32,
        step: u32,
        brush: Handle,
        flags: u32,
    ) -> i32;
    fn DestroyIcon(icon: Handle) -> i32;
    fn CreateIconIndirect(info: *const IconInfo) -> Handle;
    fn PrivateExtractIconsW(
        file: *const u16,
        index: i32,
        width: i32,
        height: i32,
        icons: *mut Handle,
        ids: *mut u32,
        count: u32,
        flags: u32,
    ) -> u32;
}

#[repr(C)]
struct StockIconInfo {
    size: u32,
    icon: Handle,
    system_image_index: i32,
    icon_index: i32,
    path: [u16; 260],
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHDefExtractIconW(
        file: *const u16,
        index: i32,
        flags: u32,
        large: *mut Handle,
        small: *mut Handle,
        size: u32,
    ) -> i32;
    fn SHGetStockIconInfo(id: u32, flags: u32, info: *mut StockIconInfo) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetObjectW(object: Handle, size: i32, result: Handle) -> i32;
    fn CreateBitmap(width: i32, height: i32, planes: u32, depth: u32, bits: *const u8) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
}

#[link(name = "gdiplus")]
unsafe extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const GdiPlusInput, output: Handle) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdipCreateBitmapFromFile(path: *const u16, bitmap: *mut Handle) -> i32;
    fn GdipCreateHICONFromBitmap(bitmap: Handle, icon: *mut Handle) -> i32;
    fn GdipDisposeImage(bitmap: Handle) -> i32;
}

pub fn brand(size: i32) -> Handle {
    // LR_SHARED keeps the module's named resource alive for the process.
    unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            std::ptr::without_provenance(BRAND_RESOURCE),
            1,
            size,
            size,
            0x8000,
        )
    }
}

pub fn draw(icon: Handle, dc: Handle, x: i32, y: i32, size: i32) {
    if !icon.is_null() {
        unsafe { DrawIconEx(dc, x, y, icon, size, size, 0, null_mut(), DRAW_NORMAL) };
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockKind {
    Application,
    Installer,
}

// HICON is a process-wide USER handle. The worker transfers ownership to the UI through a channel.
pub struct Icon(usize);

impl Icon {
    fn take(handle: Handle) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle as usize))
    }

    pub fn raw(&self) -> Handle {
        self.0 as Handle
    }

    pub fn from_ico_file(file: &Path, size: u16) -> Option<Self> {
        // LR_LOADFROMFILE creates a non-shared HICON owned by this wrapper and destroyed on drop.
        let handle = unsafe {
            LoadImageW(
                null_mut(),
                wide(file).as_ptr(),
                1,
                i32::from(size),
                i32::from(size),
                0x0010,
            )
        };
        Self::take(handle)
    }

    pub fn from_resource(file: &Path, index: i32, size: u16) -> Option<Self> {
        let wide_path = wide(file);
        let mut icon = null_mut();
        let status = unsafe {
            SHDefExtractIconW(
                wide_path.as_ptr(),
                index,
                0,
                &mut icon,
                null_mut(),
                u32::from(size),
            )
        };
        let icon = Self::take(icon);
        if status == 0 {
            return icon;
        }
        let mut extracted_handle = null_mut();
        let mut id = 0;
        let count = unsafe {
            PrivateExtractIconsW(
                wide_path.as_ptr(),
                index,
                i32::from(size),
                i32::from(size),
                &mut extracted_handle,
                &mut id,
                1,
                0,
            )
        };
        let extracted = Self::take(extracted_handle);
        if count > 0 && count != u32::MAX {
            extracted
        } else {
            None
        }
    }

    pub fn stock(kind: StockKind, size: u16) -> Option<Self> {
        let siid = match kind {
            StockKind::Application => 2,
            StockKind::Installer => 82,
        };
        // SHSTOCKICONINFO requires cbSize initialized before querying the shell stock icon location or handle.
        let mut info = StockIconInfo {
            size: std::mem::size_of::<StockIconInfo>() as u32,
            icon: null_mut(),
            system_image_index: 0,
            icon_index: 0,
            path: [0; 260],
        };
        let hr = unsafe { SHGetStockIconInfo(siid, 0, &mut info) };
        let location_handle = Self::take(info.icon);
        drop(location_handle);
        if hr == 0 && info.path[0] != 0 {
            let path = PathBuf::from(from_wide(&info.path));
            if let Some(icon) = Self::from_resource(&path, info.icon_index, size) {
                return Some(icon);
            }
        }
        info.icon = null_mut();
        let hr = unsafe { SHGetStockIconInfo(siid, 0x0100, &mut info) };
        let icon = Self::take(info.icon);
        if hr == 0 { icon } else { None }
    }

    pub fn from_app_id(id: &str, size: u16) -> Option<Self> {
        let image = shell::app_bitmap(id, i32::from(size)).ok()?;
        if image.is_null() {
            return None;
        }
        let icon = Self::from_bitmap(image);
        unsafe { DeleteObject(image) };
        icon
    }

    fn from_bitmap(color: Handle) -> Option<Self> {
        let mut bitmap = std::mem::MaybeUninit::<Bitmap>::uninit();
        let size = std::mem::size_of::<Bitmap>() as i32;
        // GetObjectW reports the actual Shell bitmap dimensions before the mask is allocated.
        let bitmap = unsafe {
            if GetObjectW(color, size, bitmap.as_mut_ptr().cast()) != size {
                return None;
            }
            bitmap.assume_init()
        };
        let width = usize::try_from(bitmap.width).ok()?;
        let height = usize::try_from(bitmap.height).ok()?;
        if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
            return None;
        }
        let pixels = vec![0; width.div_ceil(16) * 2 * height];
        unsafe {
            let mask = CreateBitmap(bitmap.width, bitmap.height, 1, 1, pixels.as_ptr());
            if mask.is_null() {
                return None;
            }
            let result = CreateIconIndirect(&IconInfo {
                icon: 1,
                x: 0,
                y: 0,
                mask,
                color,
            });
            DeleteObject(mask);
            Self::take(result)
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.raw()) };
    }
}

pub struct Imaging(usize);

impl Imaging {
    pub fn new() -> Option<Self> {
        let mut token = 0;
        let input = GdiPlusInput {
            version: 1,
            callback: null_mut(),
            suppress_thread: 0,
            suppress_codecs: 1,
        };
        (unsafe { GdiplusStartup(&mut token, &input, null_mut()) } == 0).then_some(Self(token))
    }

    pub fn load_icon(&self, path: &Path) -> Option<Icon> {
        let mut bitmap = null_mut();
        let mut icon = null_mut();
        // The copied HICON remains valid after the decoded image and GDI+ session are released.
        unsafe {
            if GdipCreateBitmapFromFile(wide(path).as_ptr(), &mut bitmap) != 0 {
                return None;
            }
            let result = GdipCreateHICONFromBitmap(bitmap, &mut icon);
            GdipDisposeImage(bitmap);
            (result == 0).then(|| Icon::take(icon)).flatten()
        }
    }
}

impl Drop for Imaging {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.0) };
    }
}
