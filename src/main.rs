// Signifer: после щелчка по полю ввода показывает у курсора мыши флажок текущей раскладки
// и ведёт его за мышью, пока флажок на экране. Настройки — окно из значка в трее (settings.rs).
#![windows_subsystem = "windows"]

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, GetKeyboardLayout, VK_SHIFT};

mod focus;
mod settings;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_CLICKED: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_MOVED: u32 = WM_APP + 3;
/// Это было выделение текста, а не щелчок: флажок не нужен, а уже показанный — спрятать.
const WM_CANCEL: u32 = WM_APP + 4;
const TIMER_CHECK: usize = 1;
const TIMER_HIDE: usize = 2;
/// Пауза перед проверкой: приложение должно успеть поставить фокус и каретку.
const CHECK_DELAY_MS: u32 = 60;
/// Зазор между точкой курсора мыши и флажком при 100 % масштаба.
const GAP: i32 = 14;

const SIZE_MIN: i32 = 8;
const SIZE_MAX: i32 = 128;
const SHOW_MIN: u32 = 100;
const SHOW_MAX: u32 = 30000;

/// Места вокруг курсора: (dx, dy, ключ в файле, подпись). dx/dy: -1 слева/сверху, 1 справа/снизу.
const POSITIONS: [(i32, i32, &str, &str); 8] = [
    (-1, -1, "top-left", "Слева сверху"),
    (0, -1, "top", "Сверху"),
    (1, -1, "top-right", "Справа сверху"),
    (-1, 0, "left", "Слева"),
    (1, 0, "right", "Справа"),
    (-1, 1, "bottom-left", "Слева снизу"),
    (0, 1, "bottom", "Снизу"),
    (1, 1, "bottom-right", "Справа снизу"),
];

const ID_EXIT: usize = 1;
const ID_SETTINGS: usize = 2;

/// Окно флажка: в него поток перехвата шлёт щелчки и движения мыши.
static FLAG_WND: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static FLAG_VISIBLE: AtomicBool = AtomicBool::new(false);
static IBEAM: AtomicUsize = AtomicUsize::new(0);
/// Надписи по-русски, если интерфейс Windows русский; иначе по-английски.
static RUSSIAN_UI: AtomicBool = AtomicBool::new(false);

/// Язык, выбранный в настройках: 0 — не выбран (как в Windows), 1 — русский, 2 — английский.
static LANG_SETTING: AtomicU8 = AtomicU8::new(0);

/// Выбранный в настройках язык: Some(true) — русский, Some(false) — английский, None — как в Windows.
pub(crate) fn lang_setting() -> Option<bool> {
    match LANG_SETTING.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Язык надписей: переменная SIGNIFER_LANG (ru или en) для проверки, иначе выбранный в настройках,
/// иначе язык интерфейса Windows.
fn init_ui_language() {
    let ru = match std::env::var("SIGNIFER_LANG").as_deref() {
        Ok("ru") => true,
        Ok("en") => false,
        _ => lang_setting().unwrap_or_else(|| (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x19),
    };
    RUSSIAN_UI.store(ru, Ordering::Relaxed);
}

/// Сменить язык из окна настроек: надписи и подсказка значка в трее — сразу.
pub(crate) fn set_language(lang: Option<bool>) {
    LANG_SETTING.store(match lang { Some(true) => 1, Some(false) => 2, None => 0 }, Ordering::Relaxed);
    init_ui_language();
    unsafe {
        let tray = FindWindowW(wide("signifer-tray").as_ptr(), null());
        if !tray.is_null() {
            let mut nid = tray_data(tray);
            nid.uFlags = NIF_TIP;
            set_tip(&mut nid);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
}

/// Подсказка значка в трее: название, версия и что делает.
fn set_tip(nid: &mut NOTIFYICONDATAW) {
    let tip: Vec<u16> = format!("Signifer {} — {}", env!("CARGO_PKG_VERSION"), tr("флажок раскладки", "keyboard layout flag")).encode_utf16().collect();
    nid.szTip = [0; 128];
    nid.szTip[..tip.len()].copy_from_slice(&tip);
}

/// Надпись на языке интерфейса.
pub(crate) fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if RUSSIAN_UI.load(Ordering::Relaxed) { ru } else { en }
}

thread_local! {
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    /// Последний щелчок: был ли курсор мыши текстовой палочкой и где щёлкнули.
    static CLICK: Cell<(bool, POINT)> = const { Cell::new((false, POINT { x: 0, y: 0 })) };
    /// Поток окна, где щёлкнули: по нему следим за раскладкой, пока флажок на экране.
    static TARGET_TID: Cell<u32> = const { Cell::new(0) };
    static LANG: Cell<u16> = const { Cell::new(0) };
    /// Высота флажка при 100 % масштаба, ширина — в полтора раза больше.
    static SIZE: Cell<i32> = const { Cell::new(16) };
    static SHOW_MS: Cell<u32> = const { Cell::new(900) };
    static POS_IDX: Cell<usize> = const { Cell::new(7) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

fn unpack(lp: LPARAM) -> POINT {
    POINT { x: (lp & 0xffff) as u16 as i16 as i32, y: ((lp >> 16) & 0xffff) as u16 as i16 as i32 }
}

fn pack(p: POINT) -> LPARAM {
    (p.x as u16 as u32 | (p.y as u16 as u32) << 16) as LPARAM
}

// ---------- настройки ----------

fn settings_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|a| std::path::Path::new(&a).join("signifer").join("settings.ini"))
}

fn load_settings() {
    let Some(p) = settings_path() else { return };
    let Ok(bytes) = std::fs::read(p) else { return };
    // Файл могли пересохранить Блокнотом: с меткой BOM или в ANSI. Ключи и значения — ASCII,
    // поэтому байты не в UTF-8 (русские комментарии в ANSI) не мешают прочитать остальное.
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "size" => {
                // Отрицательное, дробное и не влезающее в число пропускается (решение Романа).
                if let Ok(n) = v.parse::<u32>() {
                    SIZE.set(n.min(SIZE_MAX as u32).max(SIZE_MIN as u32) as i32);
                }
            }
            "show_ms" => {
                if let Ok(n) = v.parse::<u32>() {
                    SHOW_MS.set(n.clamp(SHOW_MIN, SHOW_MAX));
                }
            }
            "position" => {
                if let Some(i) = POSITIONS.iter().position(|p| p.2 == v) {
                    POS_IDX.set(i);
                }
            }
            "language" => match v {
                "ru" => LANG_SETTING.store(1, Ordering::Relaxed),
                "en" => LANG_SETTING.store(2, Ordering::Relaxed),
                _ => {}
            },
            _ => {}
        }
    }
}

/// Записать настройки в файл. Ошибка — с причиной, её показывает окно настроек.
fn save_settings() -> std::io::Result<()> {
    let Some(p) = settings_path() else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA"));
    };
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = format!(
        "# высота флажка в пикселях при 100 % масштаба ({SIZE_MIN}–{SIZE_MAX}), ширина в 1,5 раза больше\nsize={}\n\
         # сколько флажок на экране, мс ({SHOW_MIN}–{SHOW_MAX})\nshow_ms={}\n\
         # где флажок относительно курсора мыши: top-left, top, top-right, left, right, bottom-left, bottom, bottom-right\nposition={}\n",
        SIZE.get(),
        SHOW_MS.get(),
        POSITIONS[POS_IDX.get()].2
    );
    if let Some(ru) = lang_setting() {
        text.push_str(&format!("# язык надписей: ru или en; без строки — как в Windows\nlanguage={}\n", if ru { "ru" } else { "en" }));
    }
    std::fs::write(p, text)
}

// ---------- рисование ----------

unsafe fn fill(hdc: HDC, l: i32, t: i32, r: i32, b: i32, c: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(c);
        FillRect(hdc, &RECT { left: l, top: t, right: r, bottom: b }, br);
        DeleteObject(br);
    }
}

unsafe fn ui_font(px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0,
            CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr(),
        )
    }
}

/// Рисует флаг раскладки на весь прямоугольник окна.
unsafe fn draw_flag(hdc: HDC, w: i32, h: i32, lang: u16) {
    unsafe {
        match lang {
            // Русский: бело-сине-красный триколор.
            l if l & 0x3ff == 0x19 => {
                fill(hdc, 0, 0, w, h / 3, rgb(255, 255, 255));
                fill(hdc, 0, h / 3, w, h * 2 / 3, rgb(0, 57, 166));
                fill(hdc, 0, h * 2 / 3, w, h, rgb(213, 43, 30));
            }
            // Английский (США): 13 полос и синий крыж, звёзды на таком размере не видны.
            0x0409 => {
                for i in 0..13 {
                    let c = if i % 2 == 0 { rgb(178, 34, 52) } else { rgb(255, 255, 255) };
                    fill(hdc, 0, i * h / 13, w, (i + 1) * h / 13, c);
                }
                fill(hdc, 0, 0, w * 2 / 5, h * 7 / 13, rgb(60, 59, 110));
            }
            // Остальные языки: серая плашка с двухбуквенным кодом.
            _ => {
                fill(hdc, 0, 0, w, h, rgb(70, 70, 70));
                let mut buf = [0u16; 85];
                let n = LCIDToLocaleName(lang as u32, buf.as_mut_ptr(), buf.len() as i32, 0);
                let mut text: Vec<u16> = if n > 2 { buf[..2].to_vec() } else { "??".encode_utf16().collect() };
                for ch in text.iter_mut() {
                    if (b'a' as u16..=b'z' as u16).contains(ch) {
                        *ch -= 32;
                    }
                }
                SetBkMode(hdc, TRANSPARENT as _);
                SetTextColor(hdc, rgb(255, 255, 255));
                let font = ui_font(h * 3 / 4, FW_SEMIBOLD as i32);
                let old = SelectObject(hdc, font);
                let mut rc = RECT { left: 0, top: 0, right: w, bottom: h };
                DrawTextW(hdc, text.as_ptr(), text.len() as i32, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old);
                DeleteObject(font);
            }
        }
    }
}

/// Тонкая серая рамка по скруглённому краю флажка: белая полоса не сливается со светлым фоном,
/// флаг не теряется на тёмном. Толщина — 1 px при 100 % масштаба, скругление как у области окна.
unsafe fn draw_flag_frame(hdc: HDC, w: i32, h: i32, dpi: i32) {
    unsafe {
        let bw = ((dpi + 48) / 96).max(1);
        let r = (h / 4).max(2);
        let pen = CreatePen(PS_INSIDEFRAME, bw, rgb(128, 128, 128));
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        RoundRect(hdc, 0, 0, w, h, r, r);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
    }
}

/// Маски значка (клавиатура с плашкой, Fluent UI System Icons, MIT) заранее отрисованы
/// в нескольких размерах: байт размера n, затем n*n байт непрозрачности.
static ICON_ALPHA: &[u8] = include_bytes!("../assets/icon.alpha");

/// Тёмная ли панель задач (от неё зависит цвет значка в трее).
pub(crate) fn taskbar_dark() -> bool {
    unsafe { settings::reg_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "SystemUsesLightTheme") == Some(0) }
}

/// Значок размером n×n: белый для тёмного фона, чёрный для светлого.
/// Берётся маска нужного размера, если её нет — ближайшая большая с уменьшением по соседней точке.
pub(crate) unsafe fn make_icon(n: i32, white: bool) -> HICON {
    unsafe {
        let n = n.max(16);
        let mut masks = Vec::new();
        let mut i = 0;
        while i < ICON_ALPHA.len() {
            let s = ICON_ALPHA[i] as usize;
            masks.push((s as i32, &ICON_ALPHA[i + 1..i + 1 + s * s]));
            i += 1 + s * s;
        }
        let (s, a) = masks.iter().find(|m| m.0 >= n).copied().unwrap_or(*masks.last().unwrap());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = n;
        bi.bmiHeader.biHeight = -n;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let color = CreateDIBSection(null_mut(), &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (n * n) as usize);
        let rgb_part = if white { 0x00FF_FFFF } else { 0x0000_0000 };
        for y in 0..n {
            for x in 0..n {
                let v = a[((y * s / n) * s + x * s / n) as usize] as u32;
                px[(y * n + x) as usize] = v << 24 | rgb_part;
            }
        }
        let mask = CreateBitmap(n, n, 1, 1, null());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}
// ---------- флажок ----------

unsafe fn dpi_at(pt: POINT) -> i32 {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) != 0 {
            dx = 96;
        }
        dx as i32
    }
}

/// Ставит флажок у курсора мыши с той стороны, что выбрана в настройках.
unsafe fn place_at_mouse(hwnd: HWND, pt: POINT) {
    unsafe {
        let dpi = dpi_at(pt);
        let s = |v: i32| v * dpi / 96;
        let h = s(SIZE.get());
        let w = h * 3 / 2;
        let gap = s(GAP);
        let (dx, dy, _, _) = POSITIONS[POS_IDX.get()];
        let x = match dx {
            -1 => pt.x - gap - w,
            0 => pt.x - w / 2,
            _ => pt.x + gap,
        };
        let y = match dy {
            -1 => pt.y - gap - h,
            0 => pt.y - h / 2,
            _ => pt.y + gap,
        };
        let mut cur: RECT = zeroed();
        GetWindowRect(hwnd, &mut cur);
        if cur.right - cur.left != w || cur.bottom - cur.top != h {
            let r = (h / 4).max(2);
            SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r), 0);
        }
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

/// Журнал для отладки: пишется, только если задана переменная окружения SIGNIFER_LOG (путь к файлу).
fn debug_log(line: &str) {
    if let Some(p) = std::env::var_os("SIGNIFER_LOG") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Системная каретка потока на экране, если она есть.
unsafe fn caret_rect(gui: &GUITHREADINFO) -> Option<RECT> {
    unsafe {
        if gui.hwndCaret.is_null() || gui.rcCaret.bottom <= gui.rcCaret.top {
            return None;
        }
        let mut p1 = POINT { x: gui.rcCaret.left, y: gui.rcCaret.top };
        let mut p2 = POINT { x: gui.rcCaret.right, y: gui.rcCaret.bottom };
        ClientToScreen(gui.hwndCaret, &mut p1);
        ClientToScreen(gui.hwndCaret, &mut p2);
        Some(RECT { left: p1.x, top: p1.y, right: p2.x, bottom: p2.y })
    }
}

/// Через CHECK_DELAY_MS после щелчка: щёлкнули ли в поле ввода, какая там раскладка.
unsafe fn check(hwnd: HWND) {
    unsafe {
        let (ibeam, pt) = CLICK.get();
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return;
        }
        let tid = GetWindowThreadProcessId(fg, null_mut());
        let mut gui: GUITHREADINFO = zeroed();
        gui.cbSize = size_of::<GUITHREADINFO>() as u32;
        GetGUIThreadInfo(tid, &mut gui);
        let focus_wnd = if gui.hwndFocus.is_null() { fg } else { gui.hwndFocus };
        // Каретка: через MSAA (Chrome, Electron, Telegram) или системная (обычные программы).
        let caret: Option<RECT> = focus::caret(focus_wnd)
            .map(|(x, y, w, h)| RECT { left: x, top: y, right: x + w, bottom: y + h })
            .or_else(|| caret_rect(&gui));
        let mut trace = String::new();
        let at = focus::editable_at(pt, &mut trace);
        // Щелчок в поле переносит каретку на строку щелчка; щелчок по папке или значку — нет.
        let caret_on_click_line = caret.is_some_and(|c| {
            let tol = (c.bottom - c.top).max(8);
            pt.y >= c.top - tol && pt.y <= c.bottom + tol
        });
        // Над настоящим полем курсор мыши — текстовая палочка. Без неё не показываем:
        // Проводник, например, называет имена файлов в списке «текстовыми полями».
        let show = ibeam
            && match at {
                Some(field) => field,
                None => caret_on_click_line,
            };
        debug_log(&format!(
            "ibeam={ibeam} caret={:?} on_line={caret_on_click_line} editable_at={at:?} show={show} chain:{trace}",
            caret.map(|c| (c.left, c.top, c.bottom))
        ));
        if !show {
            return;
        }
        TARGET_TID.set(tid);
        LANG.set((GetKeyboardLayout(tid) as usize & 0xffff) as u16);
        let mut now = pt;
        GetCursorPos(&mut now);
        place_at_mouse(hwnd, now);
        InvalidateRect(hwnd, null(), 1);
        FLAG_VISIBLE.store(true, Ordering::Relaxed);
        SetTimer(hwnd, TIMER_HIDE, SHOW_MS.get(), None);
    }
}

unsafe extern "system" fn flag_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLICKED => {
                CLICK.set((wp != 0, unpack(lp)));
                // Второй щелчок (двойной — выделение слова) спрячет флажок через WM_CANCEL.
                SetTimer(hwnd, TIMER_CHECK, CHECK_DELAY_MS, None);
                0
            }
            WM_CANCEL => {
                // В журнал — строка на отпускание кнопки с причиной отмены (1 — двойной, 2 — протяжка, 3 — Shift).
                let why = match wp { 1 => "double", 2 => "drag", 3 => "shift", _ => "" };
                if !why.is_empty() {
                    debug_log(&format!("cancel={why} show=false"));
                }
                KillTimer(hwnd, TIMER_CHECK);
                KillTimer(hwnd, TIMER_HIDE);
                FLAG_VISIBLE.store(false, Ordering::Relaxed);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_MOVED => {
                if FLAG_VISIBLE.load(Ordering::Relaxed) {
                    place_at_mouse(hwnd, unpack(lp));
                    // Раскладку сменили, пока флажок на экране, — перерисовать.
                    let lang = (GetKeyboardLayout(TARGET_TID.get()) as usize & 0xffff) as u16;
                    if lang != LANG.get() {
                        LANG.set(lang);
                        InvalidateRect(hwnd, null(), 1);
                    }
                }
                0
            }
            WM_TIMER => {
                KillTimer(hwnd, wp);
                match wp {
                    TIMER_CHECK => check(hwnd),
                    TIMER_HIDE => {
                        FLAG_VISIBLE.store(false, Ordering::Relaxed);
                        ShowWindow(hwnd, SW_HIDE);
                    }
                    _ => {}
                }
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = zeroed();
                GetClientRect(hwnd, &mut rc);
                draw_flag(hdc, rc.right, rc.bottom, LANG.get());
                draw_flag_frame(hdc, rc.right, rc.bottom, GetDpiForWindow(hwnd) as i32);
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ---------- трей ----------

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid
    }
}

unsafe fn tray_add(hwnd: HWND) {
    unsafe {
        let mut nid = tray_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = make_icon(GetSystemMetrics(SM_CXSMICON), taskbar_dark());
        set_tip(&mut nid);
        Shell_NotifyIconW(NIM_ADD, &nid);
        DestroyIcon(nid.hIcon);
    }
}

unsafe fn tray_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, ID_SETTINGS, wide(tr("Настройки", "Settings")).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, ID_EXIT, wide(tr("Выход", "Exit")).as_ptr());
        SetMenuDefaultItem(menu, ID_SETTINGS as u32, 0);

        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null()) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            ID_SETTINGS => settings::open(),
            ID_EXIT => {
                Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
                PostQuitMessage(0);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_TRAY {
            match (lp & 0xffff) as u32 {
                WM_LBUTTONUP => settings::open(),
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            }
            return 0;
        }
        if msg == WM_CLOSE {
            // Закрытие снаружи (build.ps1 перед заменой exe): убрать значок и выйти.
            Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
            PostQuitMessage(0);
            return 0;
        }
        if msg == WM_SETTINGCHANGE {
            // Сменилась тема Windows: перекрасить значок под новый цвет панели задач.
            let mut nid = tray_data(hwnd);
            nid.uFlags = NIF_ICON;
            nid.hIcon = make_icon(GetSystemMetrics(SM_CXSMICON), taskbar_dark());
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            DestroyIcon(nid.hIcon);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_SETTINGCHANGE {
            // Сменилась тема Windows: перекрасить значок под новый цвет панели задач.
            let mut nid = tray_data(hwnd);
            nid.uFlags = NIF_ICON;
            nid.hIcon = make_icon(GetSystemMetrics(SM_CXSMICON), taskbar_dark());
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            DestroyIcon(nid.hIcon);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == TASKBAR_CREATED.get() && msg != 0 {
            // Проводник перезапустился — значок надо добавить заново.
            tray_add(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

// ---------- перехват мыши (отдельный поток) ----------

thread_local! {
    /// Нажатие левой кнопки: где, когда (мс) и какое по счёту подряд (1 — одиночное, 2 — двойной щелчок…).
    static DOWN: Cell<(POINT, u32, u32)> = const { Cell::new((POINT { x: 0, y: 0 }, 0, 0)) };
}

/// Только отдаёт щелчки и движения окну флажка. Свой поток, чтобы мышь никогда не ждала программу.
/// Выделение текста флажок не вызывает: протяжка мышью, двойной и тройной щелчок, Shift+щелчок.
unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lp as *const MSLLHOOKSTRUCT);
            let flag = FLAG_WND.load(Ordering::Relaxed);
            match wp as u32 {
                WM_LBUTTONDOWN => {
                    let (prev, prev_t, prev_n) = DOWN.get();
                    let near = (info.pt.x - prev.x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2
                        && (info.pt.y - prev.y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2;
                    let quick = info.time.wrapping_sub(prev_t) <= GetDoubleClickTime();
                    let n = if near && quick { prev_n + 1 } else { 1 };
                    DOWN.set((info.pt, info.time, n));
                    if n >= 2 {
                        PostMessageW(flag, WM_CANCEL, 0, 0);
                    }
                }
                WM_LBUTTONUP => {
                    let (down, _, n) = DOWN.get();
                    let dragged = (info.pt.x - down.x).abs() > GetSystemMetrics(SM_CXDRAG)
                        || (info.pt.y - down.y).abs() > GetSystemMetrics(SM_CYDRAG);
                    let shift = GetAsyncKeyState(VK_SHIFT as i32) < 0;
                    if n >= 2 || dragged || shift {
                        let why = if n >= 2 { 1 } else if dragged { 2 } else { 3 };
                        PostMessageW(flag, WM_CANCEL, why, 0);
                        return CallNextHookEx(null_mut(), code, wp, lp);
                    }
                    let mut ci: CURSORINFO = zeroed();
                    ci.cbSize = size_of::<CURSORINFO>() as u32;
                    let ibeam = GetCursorInfo(&mut ci) != 0 && ci.hCursor as usize == IBEAM.load(Ordering::Relaxed);
                    PostMessageW(flag, WM_CLICKED, ibeam as usize, pack(info.pt));
                }
                WM_MOUSEMOVE if FLAG_VISIBLE.load(Ordering::Relaxed) => {
                    PostMessageW(flag, WM_MOVED, 0, pack(info.pt));
                }
                _ => {}
            }
        }
        CallNextHookEx(null_mut(), code, wp, lp)
    }
}

fn hook_thread() {
    unsafe {
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), GetModuleHandleW(null()), 0);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
        UnhookWindowsHookEx(hook);
    }
}

unsafe fn register(name: &[u16], proc_: WNDPROC, hinst: HINSTANCE, bg: HBRUSH, cursor: HCURSOR) {
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: proc_,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: cursor,
            hbrBackground: bg,
            lpszMenuName: null(),
            lpszClassName: name.as_ptr(),
        };
        RegisterClassW(&wc);
    }
}

fn main() {
    unsafe {
        // Второй экземпляр сразу выходит.
        let name = wide("Local\\signifer-single-instance");
        let _mutex = CreateMutexW(null(), 0, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }

        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        windows_sys::Win32::System::Com::CoInitializeEx(null(), windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32);
        load_settings();
        init_ui_language();
        let hinst = GetModuleHandleW(null());
        IBEAM.store(LoadCursorW(null_mut(), IDC_IBEAM) as usize, Ordering::Relaxed);

        let flag_cls = wide("signifer");
        let tray_cls = wide("signifer-tray");
        register(&flag_cls, Some(flag_proc), hinst, null_mut(), null_mut());
        register(&tray_cls, Some(tray_proc), hinst, null_mut(), null_mut());

        // Окно флажка: без фокуса, поверх всех, прозрачное для мыши, без кнопки на панели задач.
        let flag = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            flag_cls.as_ptr(), flag_cls.as_ptr(), WS_POPUP,
            0, 0, 1, 1, null_mut(), null_mut(), hinst, null(),
        );
        SetLayeredWindowAttributes(flag, 0, 240, LWA_ALPHA);
        FLAG_WND.store(flag, Ordering::Relaxed);

        // Невидимое окно для значка в трее и его меню.
        let tray = CreateWindowExW(
            WS_EX_TOOLWINDOW, tray_cls.as_ptr(), tray_cls.as_ptr(), WS_POPUP,
            0, 0, 0, 0, null_mut(), null_mut(), hinst, null(),
        );
        TASKBAR_CREATED.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
        tray_add(tray);

        std::thread::spawn(hook_thread);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Shell_NotifyIconW(NIM_DELETE, &tray_data(tray));
    }
}
