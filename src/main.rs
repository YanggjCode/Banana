//! One banana bunch stays where you place it and never falls.
//! Double-click the bunch to drop other pieces. Those pieces fall and stack.
//! Tray: left click hides or shows. Right click opens the menu.

#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap,
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, CS_DBLCLKS, DefWindowProcW,
    DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetSystemMetrics, LoadCursorW, LoadIconW,
    LoadImageW, MessageBoxW, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor,
    SetForegroundWindow, SetWindowPos, SystemParametersInfoW, TrackPopupMenu, TranslateMessage,
    UpdateLayeredWindow, WaitMessage, GetForegroundWindow, HICON, HMENU, ICONINFO, MSG, WINDOWPOS,
    WNDCLASSW, HTCLIENT, HTTRANSPARENT, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, MA_NOACTIVATE, MB_ICONERROR, MB_OK, MF_STRING, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, ULW_ALPHA, WM_APP, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_NULL, WM_QUIT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WM_WINDOWPOSCHANGING, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, SetTimer, ShowWindow,
};

const KIND_BUNCH: u8 = 0;
const KIND_SINGLE: u8 = 1;
const KIND_PEELED: u8 = 2;
const KIND_HALF: u8 = 3;
const KIND_SLICE: u8 = 4;

const SHAKE_SECS: f32 = 0.36;
const POP_SECS: f32 = 0.28;
const GRAVITY: f32 = 3400.0;
const DRAG_SLOP: f32 = 8.0;

const MENU_RESET: usize = 1001;
const MENU_QUIT: usize = 1002;
const MENU_HIDE: usize = 1003;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Tray menu is the only time this window may come forward.
static ALLOW_RAISE: AtomicBool = AtomicBool::new(false);

struct Sprite {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

struct Banana {
    kind: u8,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    rot: f32,
    vr: f32,
    scale: f32,
    radius: f32,
    flip: bool,
    awake: bool,
    sleep_t: f32,
    shake_t: f32,
    pop: f32,
    held: bool,
    burst: bool,
}

struct Drag {
    index: usize,
    grab_dx: f32,
    grab_dy: f32,
    start_x: f32,
    start_y: f32,
    moved: bool,
}

struct Surface {
    hdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}

struct App {
    hwnd: HWND,
    origin_x: i32,
    origin_y: i32,
    w: i32,
    h: i32,
    sprites: Vec<Sprite>,
    bananas: Vec<Banana>,
    settled: Vec<u32>,
    surface: Surface,
    rng: Rng,
    max_count: usize,
    settled_dirty: bool,
    busy: bool,
    icon: HICON,
    drag: Option<Drag>,
    visible: bool,
    cover: HWND,
}

struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x1234_5678);
        Self(t | 1)
    }

    fn u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    fn f32(&mut self) -> f32 {
        (self.u32() >> 8) as f32 / 16_777_216.0
    }

    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f32()
    }
}

impl Banana {
    fn dynamic(&self) -> bool {
        self.held || self.awake || self.shake_t > 0.0 || self.pop < 1.0
    }

    fn frozen(&self) -> bool {
        self.held || self.shake_t > 0.0
    }

    fn visual(&self) -> (f32, f32, f32, f32) {
        let mut x = self.x;
        let mut rot = self.rot;
        let mut scale = self.scale;
        if self.shake_t > 0.0 {
            let t = self.shake_t.min(SHAKE_SECS);
            let env = 1.0 - t / SHAKE_SECS;
            let wave = (t * 54.0).sin();
            x += wave * 14.0 * env;
            rot += wave * 0.16 * env;
            scale *= 1.0 + 0.07 * (1.0 - (t / SHAKE_SECS * 2.0 - 1.0).abs());
        }
        if self.pop < 1.0 {
            let e = ease_out_back(self.pop).clamp(0.0, 1.35);
            scale *= 0.12 + 0.88 * e;
        }
        (x, self.y, rot, scale.max(0.01))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                let _ = SelectObject(self.hdc, self.old);
            }
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp);
            }
            let _ = DeleteDC(self.hdc);
        }
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        report(&format!("香蕉出错了:\n{info}"));
    }));
    if let Err(err) = run() {
        report(&err);
    }
}

fn run() -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let sprites = vec![
        load_sprite(include_bytes!("../assets/bunch.webp"))?,
        load_sprite(include_bytes!("../assets/single.webp"))?,
        load_sprite(include_bytes!("../assets/peeled.webp"))?,
        load_sprite(include_bytes!("../assets/half.webp"))?,
        load_sprite(include_bytes!("../assets/slice.webp"))?,
    ];

    let (origin_x, origin_y, w, h) = desktop_rect();
    if w < 64 || h < 64 {
        return Err("找不到桌面工作区".into());
    }

    unsafe {
        let module = GetModuleHandleW(PCWSTR::null()).map_err(|e| e.to_string())?;
        let instance: HINSTANCE = module.into();
        let icon = load_app_icon(instance).unwrap_or_else(|| {
            sprite_icon(&sprites[0]).unwrap_or_else(|| {
                LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default()
            })
        });
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.style = CS_DBLCLKS;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance;
        wc.hIcon = icon;
        wc.hCursor = LoadCursorW(HINSTANCE::default(), IDC_ARROW).map_err(|e| e.to_string())?;
        wc.lpszClassName = w!("BananaPile");
        if RegisterClassW(&wc) == 0 {
            return Err("窗口类注册失败".into());
        }

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("BananaPile"),
            w!("香蕉"),
            WS_POPUP,
            origin_x,
            origin_y,
            w,
            h,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        )
        .map_err(|e| e.to_string())?;

        let surface = create_surface(w, h)?;

        let mut app = App {
            hwnd,
            origin_x,
            origin_y,
            w,
            h,
            sprites,
            bananas: Vec::new(),
            settled: vec![0u32; (w as usize) * (h as usize)],
            surface,
            rng: Rng::new(),
            max_count: 0,
            settled_dirty: true,
            busy: false,
            icon,
            drag: None,
            visible: true,
            cover: HWND::default(),
        };
        app.max_count = pile_cap(w, h);
        app.spawn_initial();
        add_tray(hwnd, app.icon)?;
        app.compose()?;

        let above = GetForegroundWindow();
        let insert_after = if above.is_invalid() || above == hwnd {
            HWND_TOP
        } else {
            above
        };
        SetWindowPos(
            hwnd,
            insert_after,
            origin_x,
            origin_y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|e| e.to_string())?;
        let _ = SetTimer(hwnd, 1, 200, None);

        APP.with(|cell| {
            *cell.borrow_mut() = Some(app);
        });
    }

    let mut last = Instant::now();
    loop {
        let idle = APP.with(|cell| cell.borrow().as_ref().map(|a| !a.busy).unwrap_or(true));
        if idle {
            unsafe {
                let _ = WaitMessage();
            }
        }

        let quit = unsafe {
            let mut msg = MSG::default();
            let mut quit = false;
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            quit
        };
        if quit {
            break;
        }

        let now = Instant::now();
        let dt = (now - last).as_secs_f32().clamp(0.0, 0.05);
        last = now;

        let mut failed: Option<String> = None;
        let busy = APP.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(app) = slot.as_mut() else {
                return false;
            };
            match app.tick(dt) {
                Ok(busy) => {
                    app.busy = busy;
                    busy
                }
                Err(err) => {
                    failed = Some(err);
                    false
                }
            }
        });
        if let Some(err) = failed {
            cleanup();
            return Err(err);
        }
        if busy {
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    cleanup();
    Ok(())
}

fn cleanup() {
    let hwnd = APP.with(|cell| cell.borrow().as_ref().map(|a| a.hwnd));
    if let Some(hwnd) = hwnd {
        remove_tray(hwnd);
        APP.with(|cell| {
            cell.borrow_mut().take();
        });
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn desktop_rect() -> (i32, i32, i32, i32) {
    unsafe {
        let mut rc = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            Default::default(),
        );
        if ok.is_ok() && rc.right > rc.left + 64 && rc.bottom > rc.top + 64 {
            return (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        }
        let w = GetSystemMetrics(SM_CXSCREEN).max(640);
        let h = (GetSystemMetrics(SM_CYSCREEN) - 48).max(480);
        (0, 0, w, h)
    }
}

fn pile_cap(w: i32, h: i32) -> usize {
    let unit = (h as f32 / 1680.0).clamp(0.7, 2.2);
    let r = 74.0 * unit;
    ((w as f32 * h as f32) / (r * r * 3.15)).clamp(120.0, 340.0) as usize
}

fn base_scale(kind: u8, screen_h: i32) -> f32 {
    let unit = (screen_h as f32 / 1680.0).clamp(0.7, 2.2);
    let base = match kind {
        KIND_BUNCH => 0.50,
        KIND_SINGLE => 0.40,
        KIND_PEELED => 0.37,
        KIND_HALF => 0.36,
        _ => 0.31,
    };
    base * unit
}

fn radius_of(sprite: &Sprite, scale: f32) -> f32 {
    let hw = sprite.w as f32 * scale * 0.5;
    let hh = sprite.h as f32 * scale * 0.5;
    ((hw + hh) * 0.5) * 0.80
}

fn load_sprite(bytes: &[u8]) -> Result<Sprite, String> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = img.dimensions();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..h {
        for x in 0..w {
            if img.get_pixel(x, y)[3] > 8 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    if min_x >= max_x || min_y >= max_y {
        min_x = 0;
        min_y = 0;
        max_x = w;
        max_y = h;
    }
    let cw = (max_x - min_x) as i32;
    let ch = (max_y - min_y) as i32;
    let mut px = Vec::with_capacity((cw * ch) as usize);
    for y in min_y..max_y {
        for x in min_x..max_x {
            let p = img.get_pixel(x, y).0;
            let a = p[3] as u32;
            if a == 0 {
                px.push(0);
                continue;
            }
            let r = p[0] as u32 * a / 255;
            let g = p[1] as u32 * a / 255;
            let b = p[2] as u32 * a / 255;
            px.push(b | (g << 8) | (r << 16) | (a << 24));
        }
    }
    Ok(Sprite { w: cw, h: ch, px })
}

fn create_surface(w: i32, h: i32) -> Result<Surface, String> {
    unsafe {
        let screen = GetDC(HWND::default());
        let mem = CreateCompatibleDC(screen);
        if mem.is_invalid() {
            ReleaseDC(HWND::default(), screen);
            return Err("无法创建绘图设备".into());
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = 0;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        )
        .map_err(|e| e.to_string())?;
        ReleaseDC(HWND::default(), screen);
        if bits.is_null() {
            return Err("无法创建画面缓冲".into());
        }
        let old = SelectObject(mem, bmp);
        Ok(Surface {
            hdc: mem,
            bmp,
            old,
            bits: bits as *mut u32,
        })
    }
}

fn load_app_icon(instance: HINSTANCE) -> Option<HICON> {
    unsafe {
        // Resource id 1, embedded by build.rs from assets/banana.ico.
        let name = PCWSTR(1 as *const u16);
        let handle = LoadImageW(instance, name, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE).ok()?;
        if handle.is_invalid() {
            None
        } else {
            Some(HICON(handle.0))
        }
    }
}

fn sprite_icon(sprite: &Sprite) -> Option<HICON> {
    unsafe {
        let screen = GetDC(HWND::default());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = 32;
        bmi.bmiHeader.biHeight = -32;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        )
        .ok()?;
        ReleaseDC(HWND::default(), screen);
        if bits.is_null() {
            let _ = DeleteObject(color);
            return None;
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, 32 * 32);
        let fit = 28.0 / (sprite.w.max(sprite.h) as f32);
        blit(dst, 32, 32, &sprite.px, sprite.w, sprite.h, 16.0, 17.0, fit, 0.0, false);
        let mask = CreateBitmap(32, 32, 1, 1, None);
        if mask.is_invalid() {
            let _ = DeleteObject(color);
            return None;
        }
        let mut info: ICONINFO = std::mem::zeroed();
        info.fIcon = true.into();
        info.hbmColor = color;
        info.hbmMask = mask;
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}

fn add_tray(hwnd: HWND, icon: HICON) -> Result<(), String> {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP;
        nid.hIcon = icon;
        copy_wstr(&mut nid.szTip, "左键隐藏或显示。整串固定，双击后其他香蕉坠落");
        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            return Err("托盘图标创建失败".into());
        }
    }
    Ok(())
}

fn remove_tray(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_menu(hwnd: HWND) {
    let visible = APP.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|app| app.visible)
            .unwrap_or(true)
    });
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let hide_label: Vec<u16> = if visible {
            to_wide("取消显示")
        } else {
            to_wide("显示香蕉")
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_HIDE, PCWSTR(hide_label.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, MENU_RESET, w!("清空，回到一串"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("退出"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        ALLOW_RAISE.store(true, Ordering::SeqCst);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        ALLOW_RAISE.store(false, Ordering::SeqCst);
        let id = cmd.0 as usize;
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                match id {
                    MENU_HIDE => app.toggle_visible(),
                    MENU_RESET => app.reset(),
                    _ => {}
                }
            }
        });
        if id == MENU_QUIT {
            PostQuitMessage(0);
        }
        if let Some(app_hwnd) = APP.with(|cell| cell.borrow().as_ref().map(|app| app.hwnd)) {
            sink_window(app_hwnd);
        }
    }
}

fn sink_window(hwnd: HWND) {
    if ALLOW_RAISE.load(Ordering::Relaxed) {
        return;
    }
    let cover = APP.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(app) = slot.as_mut() else {
            return HWND::default();
        };
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.is_invalid() && fg != hwnd {
                app.cover = fg;
            }
        }
        app.cover
    });
    if cover.is_invalid() || cover == hwnd {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            cover,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
}

impl App {
    fn spawn_initial(&mut self) {
        let scale = base_scale(KIND_BUNCH, self.h);
        let radius = radius_of(&self.sprites[KIND_BUNCH as usize], scale);
        self.bananas.push(Banana {
            kind: KIND_BUNCH,
            x: self.w as f32 * 0.5,
            y: self.h as f32 - 2.0 - radius,
            vx: 0.0,
            vy: 0.0,
            rot: -0.08,
            vr: 0.0,
            scale,
            radius,
            flip: false,
            awake: false,
            sleep_t: 1.0,
            shake_t: 0.0,
            pop: 1.0,
            held: false,
            burst: false,
        });
    }

    fn reset(&mut self) {
        self.drag = None;
        self.bananas.clear();
        self.spawn_initial();
        self.settled.fill(0);
        self.settled_dirty = true;
        self.busy = true;
    }

    fn toggle_visible(&mut self) {
        self.visible = !self.visible;
        unsafe {
            if self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        if self.visible {
            sink_window(self.hwnd);
            self.settled_dirty = true;
            self.busy = true;
        }
    }

    fn tick(&mut self, dt: f32) -> Result<bool, String> {
        let mut bursts = Vec::new();
        let mut bake = false;
        for (i, banana) in self.bananas.iter_mut().enumerate() {
            if banana.shake_t > 0.0 {
                banana.shake_t += dt;
                if banana.shake_t >= SHAKE_SECS && banana.burst {
                    bursts.push(i);
                }
            }
            if banana.pop < 1.0 {
                banana.pop = (banana.pop + dt / POP_SECS).min(1.0);
                if banana.pop >= 1.0 && !banana.awake && !banana.held {
                    bake = true;
                }
            }
        }
        self.physics(dt);
        if !bursts.is_empty() {
            bursts.sort_unstable();
            bursts.dedup();
            for index in bursts.into_iter().rev() {
                if index < self.bananas.len() {
                    self.burst_around(index);
                }
            }
            self.settled_dirty = true;
        }
        if bake {
            self.settled_dirty = true;
        }

        let moving = self.bananas.iter().any(Banana::dynamic);
        if self.visible && (self.settled_dirty || moving) {
            self.compose()?;
        }
        Ok(self.visible && (self.settled_dirty || self.bananas.iter().any(Banana::dynamic)))
    }

    fn burst_around(&mut self, index: usize) {
        self.bananas[index].burst = false;
        self.bananas[index].shake_t = 0.0;
        self.bananas[index].awake = false;
        self.bananas[index].vx = 0.0;
        self.bananas[index].vy = 0.0;
        self.bananas[index].vr = 0.0;
        let parent_x = self.bananas[index].x;
        let parent_y = self.bananas[index].y;
        let parent_radius = self.bananas[index].radius;
        let kinds = self.roll_kinds();
        let room = self.max_count.saturating_sub(self.bananas.len());
        let count = kinds.len().min(room);
        for (k, kind) in kinds.into_iter().take(count).enumerate() {
            let parent = Banana {
                kind: KIND_BUNCH,
                x: parent_x,
                y: parent_y,
                vx: 0.0,
                vy: 0.0,
                rot: 0.0,
                vr: 0.0,
                scale: 1.0,
                radius: parent_radius,
                flip: false,
                awake: false,
                sleep_t: 0.0,
                shake_t: 0.0,
                pop: 1.0,
                held: false,
                burst: false,
            };
            let piece = self.child(&parent, kind, k, count.max(1));
            self.bananas.push(piece);
        }
    }

    fn roll_kinds(&mut self) -> Vec<u8> {
        let n = 6 + (self.rng.u32() % 3) as usize;
        let pool = [
            KIND_PEELED,
            KIND_HALF,
            KIND_SLICE,
            KIND_SLICE,
            KIND_PEELED,
            KIND_HALF,
        ];
        let mut kinds = Vec::with_capacity(n);
        for _ in 0..n {
            kinds.push(pool[(self.rng.u32() as usize) % pool.len()]);
        }
        kinds
    }

    fn child(&mut self, parent: &Banana, kind: u8, k: usize, n: usize) -> Banana {
        let crowd = (self.bananas.len() as f32 / self.max_count as f32).clamp(0.0, 1.0);
        let mut scale = base_scale(kind, self.h) * self.rng.range(0.84, 1.14);
        scale *= 1.0 - 0.24 * crowd;
        let radius = radius_of(&self.sprites[kind as usize], scale);
        let n = n.max(1) as f32;
        let ang = -std::f32::consts::PI
            + std::f32::consts::PI * (k as f32 + 0.5) / n
            + self.rng.range(-0.2, 0.2);
        let dist = self.rng.range(28.0, 70.0);
        let speed = self.rng.range(900.0, 1500.0);
        let mut x = parent.x + ang.cos() * dist;
        let mut y = parent.y + ang.sin() * dist;
        x = x.clamp(radius + 2.0, self.w as f32 - radius - 2.0);
        y = y.clamp(radius + 2.0, self.h as f32 - radius - 4.0);
        Banana {
            kind,
            x,
            y,
            vx: ang.cos() * speed,
            vy: ang.sin() * speed - 120.0,
            rot: self.rng.range(-2.8, 2.8),
            vr: self.rng.range(-2.2, 2.2),
            scale,
            radius,
            flip: self.rng.f32() < 0.5,
            awake: true,
            sleep_t: 0.0,
            shake_t: 0.0,
            pop: 0.0,
            held: false,
            burst: false,
        }
    }

    fn physics(&mut self, dt: f32) {
        for banana in &mut self.bananas {
            if banana.kind == KIND_BUNCH && !banana.held {
                banana.awake = false;
                banana.vx = 0.0;
                banana.vy = 0.0;
                banana.vr = 0.0;
            }
        }
        let dt = dt.min(0.033);
        let step = dt * 0.5;
        for _ in 0..2 {
            self.integrate(step);
            self.solve_collisions();
            self.solve_collisions();
            self.walls();
        }
        self.try_sleep(dt);
    }

    fn integrate(&mut self, dt: f32) {
        let drag = (1.0 - 0.45 * dt).max(0.0);
        let spin = (1.0 - 1.3 * dt).max(0.0);
        for banana in &mut self.bananas {
            if banana.kind == KIND_BUNCH || !banana.awake || banana.frozen() {
                continue;
            }
            banana.vy += GRAVITY * dt;
            if banana.vy > 2600.0 {
                banana.vy = 2600.0;
            }
            banana.vx *= drag;
            banana.vr *= spin;
            banana.x += banana.vx * dt;
            banana.y += banana.vy * dt;
            banana.rot += banana.vr * dt;
        }
    }

    fn solve_collisions(&mut self) {
        let n = self.bananas.len();
        for i in 0..n {
            if self.bananas[i].kind == KIND_BUNCH
                || !self.bananas[i].awake
                || self.bananas[i].frozen()
            {
                continue;
            }
            for j in 0..n {
                if i == j {
                    continue;
                }
                if self.bananas[j].awake && self.bananas[j].shake_t == 0.0 && j < i {
                    continue;
                }
                separate(&mut self.bananas, i, j);
            }
        }
    }

    fn walls(&mut self) {
        let width = self.w as f32;
        let floor = self.h as f32 - 2.0;
        for banana in &mut self.bananas {
            if banana.kind == KIND_BUNCH || !banana.awake || banana.frozen() {
                continue;
            }
            let r = banana.radius;
            if banana.x < r {
                banana.x = r;
                if banana.vx < 0.0 {
                    banana.vx = -banana.vx * 0.16;
                }
            } else if banana.x > width - r {
                banana.x = width - r;
                if banana.vx > 0.0 {
                    banana.vx = -banana.vx * 0.16;
                }
            }
            if banana.y < r {
                banana.y = r;
                if banana.vy < 0.0 {
                    banana.vy = -banana.vy * 0.08;
                }
            }
            if banana.y > floor - r {
                banana.y = floor - r;
                if banana.vy > 0.0 {
                    banana.vy = -banana.vy * 0.1;
                }
                banana.vx *= 0.84;
                banana.vr *= 0.72;
            }
        }
    }

    fn is_supported(&self, index: usize) -> bool {
        let banana = &self.bananas[index];
        let floor = self.h as f32 - 2.0;
        if banana.y >= floor - banana.radius - 2.5 {
            return true;
        }
        for (other_index, other) in self.bananas.iter().enumerate() {
            if other_index == index || other.awake {
                continue;
            }
            let dx = other.x - banana.x;
            let dy = other.y - banana.y;
            let reach = banana.radius + other.radius + 5.0;
            if dx * dx + dy * dy <= reach * reach && other.y + 10.0 >= banana.y {
                return true;
            }
        }
        false
    }

    fn try_sleep(&mut self, dt: f32) {
        let mut dirty = false;
        let count = self.bananas.len();
        for index in 0..count {
            if !self.bananas[index].awake
                || self.bananas[index].frozen()
                || self.bananas[index].pop < 1.0
            {
                continue;
            }
            let supported = self.is_supported(index);
            let banana = &mut self.bananas[index];
            let speed2 = banana.vx * banana.vx + banana.vy * banana.vy;
            if supported && speed2 < 26.0 * 26.0 && banana.vr.abs() < 0.75 {
                banana.vx *= 0.78;
                banana.vy *= 0.78;
                banana.vr *= 0.72;
                banana.sleep_t += dt;
                if banana.sleep_t > 0.15 {
                    banana.awake = false;
                    banana.vx = 0.0;
                    banana.vy = 0.0;
                    banana.vr = 0.0;
                    dirty = true;
                }
            } else {
                banana.sleep_t = 0.0;
            }
        }
        if dirty {
            self.settled_dirty = true;
        }
    }

    fn pick_front(&self, x: f32, y: f32) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_y = f32::MIN;
        for (index, banana) in self.bananas.iter().enumerate() {
            if banana.y < best_y {
                continue;
            }
            let (cx, cy, _, scale) = banana.visual();
            let dx = x - cx;
            let dy = y - cy;
            let r = banana.radius * (scale / banana.scale.max(0.01));
            if dx * dx + dy * dy > r * r {
                continue;
            }
            if alpha_hit(banana, &self.sprites[banana.kind as usize], x, y) {
                best_y = banana.y;
                best = Some(index);
            }
        }
        best
    }

    fn begin_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(index) = self.pick_front(x, y) else {
            return false;
        };
        if self.bananas[index].shake_t > 0.0 {
            return false;
        }
        let banana = &mut self.bananas[index];
        let (cx, cy, _, _) = banana.visual();
        banana.held = true;
        banana.awake = false;
        banana.vx = 0.0;
        banana.vy = 0.0;
        banana.vr = 0.0;
        self.drag = Some(Drag {
            index,
            grab_dx: x - cx,
            grab_dy: y - cy,
            start_x: x,
            start_y: y,
            moved: false,
        });
        self.settled_dirty = true;
        self.busy = true;
        true
    }

    fn drag_to(&mut self, x: f32, y: f32) {
        let Some(drag) = self.drag.as_ref() else {
            return;
        };
        let index = drag.index;
        let grab_dx = drag.grab_dx;
        let grab_dy = drag.grab_dy;
        let moved = (x - drag.start_x).hypot(y - drag.start_y) > DRAG_SLOP || drag.moved;
        if let Some(drag) = self.drag.as_mut() {
            drag.moved = moved;
        }
        let Some(banana) = self.bananas.get_mut(index) else {
            return;
        };
        if moved {
            let radius = banana.radius;
            banana.x = (x - grab_dx).clamp(radius, self.w as f32 - radius);
            banana.y = (y - grab_dy).clamp(radius, self.h as f32 - radius - 2.0);
        }
        self.busy = true;
    }

    fn end_drag(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let Some(banana) = self.bananas.get_mut(drag.index) else {
            return;
        };
        banana.held = false;
        if banana.kind == KIND_BUNCH {
            banana.awake = false;
            banana.vx = 0.0;
            banana.vy = 0.0;
            banana.vr = 0.0;
        } else {
            banana.awake = true;
            banana.sleep_t = 0.0;
            banana.vx = 0.0;
            banana.vy = 0.0;
            banana.vr = 0.0;
        }
        self.settled_dirty = true;
        self.busy = true;
    }

    fn on_double(&mut self, x: f32, y: f32) {
        let Some(index) = self.pick_front(x, y) else {
            return;
        };
        if self.bananas[index].kind != KIND_BUNCH {
            return;
        }
        let banana = &mut self.bananas[index];
        banana.held = false;
        banana.awake = false;
        banana.vx = 0.0;
        banana.vy = 0.0;
        banana.vr = 0.0;
        banana.shake_t = 0.001;
        banana.burst = true;
        self.drag = None;
        self.busy = true;
    }

    fn compose(&mut self) -> Result<(), String> {
        let w = self.w;
        let h = self.h;
        if self.settled_dirty {
            let mut idx = Vec::new();
            for (i, banana) in self.bananas.iter().enumerate() {
                if !banana.dynamic() {
                    idx.push(i);
                }
            }
            idx.sort_by(|&a, &b| paint_order(&self.bananas[a], &self.bananas[b]));
            self.settled.fill(0);
            paint(
                &mut self.settled,
                w,
                h,
                &self.sprites,
                &self.bananas,
                &idx,
            );
            self.settled_dirty = false;
        }

        let mut moving = Vec::new();
        for (i, banana) in self.bananas.iter().enumerate() {
            if banana.dynamic() {
                moving.push(i);
            }
        }
        moving.sort_by(|&a, &b| paint_order(&self.bananas[a], &self.bananas[b]));

        let n = (w as usize) * (h as usize);
        let bits = self.surface.bits;
        unsafe {
            std::ptr::copy_nonoverlapping(self.settled.as_ptr(), bits, n);
            let frame = std::slice::from_raw_parts_mut(bits, n);
            paint(frame, w, h, &self.sprites, &self.bananas, &moving);
        }
        self.present()
    }

    fn present(&self) -> Result<(), String> {
        unsafe {
            let dst = POINT {
                x: self.origin_x,
                y: self.origin_y,
            };
            let size = SIZE {
                cx: self.w,
                cy: self.h,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd,
                HDC::default(),
                Some(&dst),
                Some(&size),
                self.surface.hdc,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn paint_order(a: &Banana, b: &Banana) -> std::cmp::Ordering {
    a.y.total_cmp(&b.y)
        .then((a.kind == KIND_BUNCH).cmp(&(b.kind == KIND_BUNCH)))
}

fn paint(
    dst: &mut [u32],
    dst_w: i32,
    dst_h: i32,
    sprites: &[Sprite],
    bananas: &[Banana],
    idx: &[usize],
) {
    for &i in idx {
        let banana = &bananas[i];
        let sprite = &sprites[banana.kind as usize];
        let (x, y, rot, scale) = banana.visual();
        blit(
            dst,
            dst_w,
            dst_h,
            &sprite.px,
            sprite.w,
            sprite.h,
            x,
            y,
            scale,
            rot,
            banana.flip,
        );
    }
}

fn alpha_hit(banana: &Banana, sprite: &Sprite, x: f32, y: f32) -> bool {
    let (cx, cy, rot, scale) = banana.visual();
    let dx = x - cx;
    let dy = y - cy;
    let cos = rot.cos();
    let sin = rot.sin();
    let lx = dx * cos + dy * sin;
    let ly = -dx * sin + dy * cos;
    let mut sx = lx / scale + sprite.w as f32 * 0.5;
    let sy = ly / scale + sprite.h as f32 * 0.5;
    if banana.flip {
        sx = sprite.w as f32 - sx;
    }
    if sx < 0.0 || sy < 0.0 {
        return false;
    }
    let ix = sx as i32;
    let iy = sy as i32;
    if ix >= sprite.w || iy >= sprite.h {
        return false;
    }
    sprite.px[(iy * sprite.w + ix) as usize] >> 24 > 24
}

fn separate(bananas: &mut [Banana], i: usize, j: usize) {
    if i == j {
        return;
    }
    let (i, j) = if i < j { (i, j) } else { (j, i) };
    let (left, right) = bananas.split_at_mut(j);
    collide(&mut left[i], &mut right[0]);
}

fn collide(a: &mut Banana, b: &mut Banana) {
    let a_move = a.awake && !a.frozen();
    let b_move = b.awake && !b.frozen();
    if !a_move && !b_move {
        return;
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let dist2 = dx * dx + dy * dy;
    let min = a.radius + b.radius;
    if dist2 >= min * min || dist2 < 0.25 {
        return;
    }
    let dist = dist2.sqrt();
    let nx = dx / dist;
    let ny = dy / dist;
    let pen = (min - dist).min(18.0);
    if a_move && b_move {
        a.x -= nx * pen * 0.5;
        a.y -= ny * pen * 0.5;
        b.x += nx * pen * 0.5;
        b.y += ny * pen * 0.5;
    } else if a_move {
        a.x -= nx * pen;
        a.y -= ny * pen;
    } else {
        b.x += nx * pen;
        b.y += ny * pen;
    }

    let rel = (b.vx - a.vx) * nx + (b.vy - a.vy) * ny;
    if rel < 0.0 {
        let denom = if a_move && b_move { 2.0 } else { 1.0 };
        let impulse = -(1.0 + 0.08) * rel / denom;
        if a_move {
            a.vx -= impulse * nx;
            a.vy -= impulse * ny;
        }
        if b_move {
            b.vx += impulse * nx;
            b.vy += impulse * ny;
        }
    }
}

fn blit(
    dst: &mut [u32],
    dst_w: i32,
    dst_h: i32,
    src: &[u32],
    src_w: i32,
    src_h: i32,
    cx: f32,
    cy: f32,
    scale: f32,
    rot: f32,
    flip: bool,
) {
    if dst_w <= 0 || dst_h <= 0 || src_w <= 0 || src_h <= 0 || scale < 0.01 {
        return;
    }
    let cos = rot.cos();
    let sin = rot.sin();
    let hx = src_w as f32 * scale * 0.5;
    let hy = src_h as f32 * scale * 0.5;
    let ex = hx * cos.abs() + hy * sin.abs();
    let ey = hx * sin.abs() + hy * cos.abs();
    let x0 = ((cx - ex).floor() as i32).clamp(0, dst_w);
    let y0 = ((cy - ey).floor() as i32).clamp(0, dst_h);
    let x1 = ((cx + ex).ceil() as i32).clamp(0, dst_w);
    let y1 = ((cy + ey).ceil() as i32).clamp(0, dst_h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let inv = 1.0 / scale;
    let src_cx = src_w as f32 * 0.5;
    let src_cy = src_h as f32 * 0.5;
    let dst_ptr = dst.as_mut_ptr();
    let src_ptr = src.as_ptr();
    let src_w_u = src_w as u32;
    let src_h_u = src_h as u32;

    unsafe {
        for y in y0..y1 {
            let row = dst_ptr.add((y * dst_w + x0) as usize);
            let dy = y as f32 + 0.5 - cy;
            let mut lx = (x0 as f32 + 0.5 - cx) * cos + dy * sin;
            let mut ly = -(x0 as f32 + 0.5 - cx) * sin + dy * cos;
            for x in 0..(x1 - x0) {
                let mut sx = lx * inv + src_cx;
                let sy = ly * inv + src_cy;
                if flip {
                    sx = src_w as f32 - sx;
                }
                if sx >= 0.0 && sy >= 0.0 {
                    let ix = sx as i32;
                    let iy = sy as i32;
                    if (ix as u32) < src_w_u && (iy as u32) < src_h_u {
                        let p = *src_ptr.add((iy * src_w + ix) as usize);
                        let sa = p >> 24;
                        if sa == 255 {
                            *row.add(x as usize) = p;
                        } else if sa != 0 {
                            let d = *row.add(x as usize);
                            *row.add(x as usize) = over(d, p);
                        }
                    }
                }
                lx += cos;
                ly -= sin;
            }
        }
    }
}

#[inline(always)]
fn over(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    let inv = 255 - sa;
    let b = (src & 255) + ((dst & 255) * inv) / 255;
    let g = ((src >> 8) & 255) + (((dst >> 8) & 255) * inv) / 255;
    let r = ((src >> 16) & 255) + (((dst >> 16) & 255) * inv) / 255;
    let a = sa + ((dst >> 24) * inv) / 255;
    b | (g << 8) | (r << 16) | (a << 24)
}

fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    let u = t - 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}

fn copy_wstr(dst: &mut [u16], src: &str) {
    dst.fill(0);
    for (i, unit) in src.encode_utf16().enumerate() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = unit;
    }
}

fn report(msg: &str) {
    let body = to_wide(msg);
    let title = to_wide("香蕉");
    unsafe {
        let _ = MessageBoxW(
            HWND::default(),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn low_high(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    (x, y)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_WINDOWPOSCHANGING => {
            if !ALLOW_RAISE.load(Ordering::Relaxed) {
                let pos = lparam.0 as *mut WINDOWPOS;
                if !pos.is_null() {
                    let after = (*pos).hwndInsertAfter;
                    if after == HWND_TOP || after == HWND_TOPMOST {
                        (*pos).flags.0 |= SWP_NOZORDER.0;
                    }
                }
            }
        }
        WM_NCHITTEST => {
            let hit = APP.with(|cell| {
                cell.borrow().as_ref().map(|app| {
                    let (sx, sy) = low_high(lparam);
                    let x = (sx - app.origin_x) as f32;
                    let y = (sy - app.origin_y) as f32;
                    app.pick_front(x, y).is_some()
                })
            });
            if let Some(on_banana) = hit {
                let code = if on_banana { HTCLIENT as i32 } else { HTTRANSPARENT };
                return LRESULT(code as isize);
            }
        }
        WM_SETCURSOR => {
            let hand = APP.with(|cell| {
                let slot = cell.borrow();
                let Some(app) = slot.as_ref() else {
                    return false;
                };
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_err() {
                    return false;
                }
                let x = (pt.x - app.origin_x) as f32;
                let y = (pt.y - app.origin_y) as f32;
                app.pick_front(x, y).is_some()
            });
            if hand {
                if let Ok(cursor) = LoadCursorW(HINSTANCE::default(), IDC_HAND) {
                    let _ = SetCursor(cursor);
                    return LRESULT(1);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = low_high(lparam);
            let grabbed = APP.with(|cell| {
                cell.borrow_mut()
                    .as_mut()
                    .is_some_and(|app| app.begin_drag(x as f32, y as f32))
            });
            if grabbed {
                let _ = SetCapture(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let (x, y) = low_high(lparam);
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.drag_to(x as f32, y as f32);
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.end_drag();
                }
            });
            sink_window(hwnd);
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = low_high(lparam);
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.on_double(x as f32, y as f32);
                }
            });
            sink_window(hwnd);
            return LRESULT(0);
        }
        WM_TIMER => {
            sink_window(hwnd);
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 == VK_ESCAPE.0 as usize {
                let quit = APP.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    let Some(app) = slot.as_mut() else {
                        return false;
                    };
                    let alone = app.bananas.len() <= 1
                        && app.bananas.iter().all(|b| !b.dynamic());
                    if alone {
                        true
                    } else {
                        app.reset();
                        false
                    }
                });
                if quit {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
        }
        WM_APP => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONUP {
                APP.with(|cell| {
                    if let Some(app) = cell.borrow_mut().as_mut() {
                        app.toggle_visible();
                    }
                });
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
