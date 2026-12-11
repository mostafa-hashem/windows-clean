use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};

use crate::win::{Handle, from_wide, icons, wide};

pub const CLOSE: u32 = 0x0010;
pub const DESTROY: u32 = 0x0002;
pub const SIZE: u32 = 0x0005;
pub const MIN_MAX: u32 = 0x0024;
pub const PAINT: u32 = 0x000f;
pub const ERASE: u32 = 0x0014;
pub const SETTINGS_CHANGED: u32 = 0x001a;
pub const DRAW_ITEM: u32 = 0x002b;
pub const NOTIFY: u32 = 0x004e;
pub const COLOR_EDIT: u32 = 0x0133;
pub const COLOR_LIST: u32 = 0x0134;
pub const COLOR_STATIC: u32 = 0x0138;
pub const COMMAND: u32 = 0x0111;
pub const TIMER: u32 = 0x0113;
pub const FONT: u32 = 0x0030;
pub const TAB: u32 = 0x0001_0000;
pub const SCROLL_Y: u32 = 0x0020_0000;
pub const LIST_NOTIFY: u32 = 1;
pub const LIST_CHANGED: u16 = 1;
pub const EDIT_CHANGED: u16 = 0x0300;
pub const BUTTON_CLICKED: u16 = 0;
pub const SELECTED: u32 = 1;
pub const DISABLED: u32 = 4;
pub const FOCUSED: u32 = 0x10;

#[repr(C)]
pub struct DrawItem {
    kind: u32,
    pub id: u32,
    pub index: u32,
    action: u32,
    pub state: u32,
    pub control: Handle,
    pub dc: Handle,
    pub bounds: super::glass::Rect,
    data: usize,
}

#[repr(C)]
pub struct Notification {
    pub control: Handle,
    id: usize,
    pub code: u32,
}

#[repr(C)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
pub struct MinMax {
    reserved: Point,
    max_size: Point,
    max_pos: Point,
    pub min_track: Point,
    max_track: Point,
}

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
struct Message {
    window: Handle,
    msg: u32,
    w: usize,
    l: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        parameter: Handle,
    ) -> Handle;
    fn ShowWindow(window: Handle, show: i32) -> i32;
    pub fn DestroyWindow(window: Handle) -> i32;
    fn GetMessageW(message: *mut Message, window: Handle, first: u32, last: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn IsDialogMessageW(window: Handle, message: *mut Message) -> i32;
    pub fn DefWindowProcW(window: Handle, message: u32, w: usize, l: isize) -> isize;
    pub fn PostQuitMessage(code: i32);
    pub fn SetTimer(window: Handle, id: usize, interval: u32, callback: Handle) -> usize;
    pub fn KillTimer(window: Handle, id: usize) -> i32;
    fn SetWindowTextW(window: Handle, text: *const u16) -> i32;
    fn GetWindowTextW(window: Handle, text: *mut u16, length: i32) -> i32;
    fn MoveWindow(window: Handle, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
    fn EnableWindow(window: Handle, enable: i32) -> i32;
    fn IsWindowEnabled(window: Handle) -> i32;
    fn LoadCursorW(instance: Handle, cursor: *const u16) -> Handle;
    fn MessageBoxW(window: Handle, message: *const u16, caption: *const u16, style: u32) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn GetDpiForSystem() -> u32;
    fn SetFocus(window: Handle) -> Handle;
    fn SendMessageW(window: Handle, message: u32, w: usize, l: isize) -> isize;
    fn GetClientRect(window: Handle, rectangle: *mut [i32; 4]) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn WindowFromPoint(point: Point) -> Handle;
    fn GetWindowTextLengthW(window: Handle) -> i32;
    fn ShowScrollBar(window: Handle, bar: i32, show: i32) -> i32;
    fn GetKeyState(key: i32) -> i16;
}

#[link(name = "uxtheme")]
unsafe extern "system" {
    fn SetWindowTheme(window: Handle, application: *const u16, sublist: *const u16) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        output_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch: u32,
        family: *const u16,
    ) -> Handle;
    pub fn DeleteObject(object: Handle) -> i32;
}

#[repr(C)]
struct CommonControls {
    size: u32,
    classes: u32,
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn InitCommonControlsEx(controls: *const CommonControls) -> i32;
}

pub fn create_window(
    title: &str,
    class_name: &str,
    procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
) -> io::Result<(Handle, i32)> {
    let class_name = wide(class_name);
    let title = wide(title);
    // The message loop and all window handles are owned by this thread.
    unsafe {
        SetProcessDPIAware();
        let dpi = GetDpiForSystem().max(96) as i32;
        let controls = CommonControls {
            size: std::mem::size_of::<CommonControls>() as u32,
            classes: 1,
        };
        if InitCommonControlsEx(&controls) == 0 {
            return Err(io::Error::last_os_error());
        }
        let instance = GetModuleHandleW(null());
        let class = WindowClass {
            style: 0,
            procedure,
            class_extra: 0,
            window_extra: 0,
            instance,
            icon: icons::brand(32 * dpi / 96),
            cursor: LoadCursorW(null_mut(), std::ptr::without_provenance(32512)),
            background: std::ptr::without_provenance_mut(16),
            menu: null(),
            name: class_name.as_ptr(),
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let window = CreateWindowExW(
            0x1_0000,
            class_name.as_ptr(),
            title.as_ptr(),
            0x02cf_0000,
            i32::MIN,
            i32::MIN,
            1160 * dpi / 96,
            788 * dpi / 96,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        SendMessageW(window, 0x0080, 0, icons::brand(16 * dpi / 96) as isize);
        Ok((window, dpi))
    }
}

pub fn event_loop(window: Handle, search: u16, refresh: u16, cancel: u16) {
    // GetMessageW initializes the structure before IsDialogMessageW can handle Tab navigation.
    unsafe {
        ShowWindow(window, 1);
        let mut message = std::mem::MaybeUninit::<Message>::uninit();
        while GetMessageW(message.as_mut_ptr(), null_mut(), 0, 0) > 0 {
            let key = &*message.as_ptr();
            if key.msg == 0x0100 {
                let shortcut = match key.w {
                    0x46 if GetKeyState(0x11) < 0 => Some(search),
                    0x74 => Some(refresh),
                    0x1b => Some(cancel),
                    _ => None,
                };
                if let Some(id) = shortcut {
                    SendMessageW(window, COMMAND, id as usize, 0);
                    continue;
                }
            }
            if IsDialogMessageW(window, message.as_mut_ptr()) == 0 {
                TranslateMessage(message.as_ptr());
                DispatchMessageW(message.as_ptr());
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Control(pub Handle);

impl Control {
    pub fn new(
        window: Handle,
        class: &str,
        text: &str,
        style: u32,
        ex: u32,
        id: u16,
    ) -> io::Result<Self> {
        // Creation copies both strings; the parent owns the child HWND lifetime.
        let handle = unsafe {
            CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                0x5000_0000 | style,
                0,
                0,
                0,
                0,
                window,
                id as usize as Handle,
                GetModuleHandleW(null()),
                null_mut(),
            )
        };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    pub fn send(self, message: u32, w: usize, l: isize) -> isize {
        // SendMessageW uses passed pointers synchronously for the control messages here.
        unsafe { SendMessageW(self.0, message, w, l) }
    }

    pub fn place(self, x: i32, y: i32, width: i32, height: i32) {
        unsafe { MoveWindow(self.0, x, y, width.max(1), height.max(1), 1) };
    }

    pub fn text(self, text: &str) {
        unsafe {
            SetWindowTextW(self.0, wide(text).as_ptr());
            super::glass::InvalidateRect(self.0, null(), 0);
        }
    }

    pub fn read_text(self) -> String {
        let length = unsafe { GetWindowTextLengthW(self.0) }.clamp(0, 32_767) as usize;
        let mut buffer = vec![0; length + 1];
        unsafe { GetWindowTextW(self.0, buffer.as_mut_ptr(), buffer.len() as i32) };
        from_wide(&buffer).to_string_lossy().into_owned()
    }

    pub fn enable(self, enabled: bool) {
        unsafe {
            if (IsWindowEnabled(self.0) != 0) != enabled {
                EnableWindow(self.0, i32::from(enabled));
                super::glass::InvalidateRect(self.0, null(), 0);
            }
        }
    }

    pub fn focus(self) {
        unsafe { SetFocus(self.0) };
    }

    pub fn show(self, visible: bool) {
        unsafe { ShowWindow(self.0, if visible { 5 } else { 0 }) };
    }

    pub fn dark_scrollbar(self, dark: bool) {
        let theme = wide(if dark {
            "DarkMode_Explorer"
        } else {
            "Explorer"
        });
        unsafe { SetWindowTheme(self.0, theme.as_ptr(), null()) };
    }

    pub fn hide_horizontal_bar(self) {
        unsafe { ShowScrollBar(self.0, 0, 0) };
    }
}

pub fn hovered_window() -> Handle {
    let mut point = Point { x: 0, y: 0 };
    unsafe {
        if GetCursorPos(&mut point) == 0 {
            return null_mut();
        }
        WindowFromPoint(point)
    }
}

pub fn client_size(window: Handle) -> (i32, i32) {
    let mut rectangle = [0; 4];
    unsafe { GetClientRect(window, &mut rectangle) };
    (rectangle[2], rectangle[3])
}

pub fn font(dpi: i32, points: i32, weight: i32) -> Handle {
    unsafe {
        CreateFontW(
            -points * dpi / 72,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            wide("Segoe UI").as_ptr(),
        )
    }
}

pub fn message(owner: Handle, heading: &str, text: &str) {
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide(heading).as_ptr(), 0x0030) };
}

#[repr(C)]
struct Column {
    mask: u32,
    format: i32,
    width: i32,
    text: *const u16,
    text_max: i32,
    subitem: i32,
    image: i32,
    order: i32,
    minimum: i32,
    default_width: i32,
    ideal: i32,
}

#[repr(C)]
struct Item {
    mask: u32,
    item: i32,
    subitem: i32,
    state: u32,
    state_mask: u32,
    text: *const u16,
    text_max: i32,
    image: i32,
    param: isize,
    indent: i32,
    group: i32,
    columns: u32,
    column_ptr: *mut u32,
    column_format: *mut c_void,
    group_index: i32,
}

pub fn add_column(list: Control, index: usize, width: i32, title: &str) {
    let name = wide(title);
    let column = Column {
        mask: 6,
        format: 0,
        width,
        text: name.as_ptr(),
        text_max: 0,
        subitem: 0,
        image: 0,
        order: 0,
        minimum: 0,
        default_width: 0,
        ideal: 0,
    };
    list.send(0x1000 + 97, index, &column as *const Column as isize);
}

pub fn add_checked_row(list: Control, index: usize, category: &str, path: &str) -> bool {
    let category = wide(category);
    let path = wide(path);
    // A zeroed LVITEMW has no optional fields enabled.
    let mut item: Item = unsafe { std::mem::zeroed() };
    item.mask = 1;
    item.item = index as i32;
    item.text = category.as_ptr();
    let inserted = list.send(0x1000 + 77, 0, &item as *const Item as isize);
    if inserted != index as isize {
        return false;
    }
    item.subitem = 1;
    item.text = path.as_ptr();
    list.send(0x1000 + 116, index, &item as *const Item as isize);
    true
}
