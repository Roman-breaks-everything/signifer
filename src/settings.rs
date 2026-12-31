// Окно настроек, нарисованное вручную в стиле окна расстановки topbar: светлый (или тёмный,
// как в Windows) фон, карточки со скруглением 8, Segoe UI, сетка 4, акцентный цвет Windows.
// Правки живут в окне, пока не нажата «Сохранить»; закрыть без сохранения — крестиком или Esc.

use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{draw_flag, rgb, save_settings, wide, POSITIONS, POS_IDX, SHOW_MAX, SHOW_MIN, SHOW_MS, SIZE, SIZE_MAX, SIZE_MIN};

// Размеры в логических пикселях (сетка 4).
const W: i32 = 368;
const PAD: i32 = 16;
const ROW_H: i32 = 32;
const STEP_W: i32 = 148; // поле с кнопками − и +
const BTN_W: i32 = 32;
const CELL_W: i32 = 72;
const CELL_H: i32 = 48;
const CELL_GAP: i32 = 4;
const Y_SIZE: i32 = PAD;
const Y_SHOW: i32 = Y_SIZE + ROW_H + 8;
const Y_LANG: i32 = Y_SHOW + ROW_H + 8;
const Y_POS_LABEL: i32 = Y_LANG + ROW_H + 24;
const Y_GRID: i32 = Y_POS_LABEL + 28;
const GRID_W: i32 = CELL_W * 3 + CELL_GAP * 2;
const GRID_H: i32 = CELL_H * 3 + CELL_GAP * 2;
const Y_HINT: i32 = Y_GRID + GRID_H + 16; // подсказка или ошибка сохранения
const Y_FOOT: i32 = Y_HINT + 20 + 12; // версия и кнопка «Сохранить»
const SAVE_W: i32 = 120;
const H: i32 = Y_FOOT + ROW_H + PAD;

const TIMER_REPEAT: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Size,
    Show,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    None,
    Minus(Field),
    Plus(Field),
    Value(Field),
    Pos(usize),
    /// Выпадающий список языка.
    Lang,
    Save,
}

struct State {
    hwnd: HWND,
    dark: bool,
    accent: COLORREF,
    hover: Hit,
    pressed: Hit,
    /// Поле, в которое сейчас вводят число с клавиатуры, и набранный текст.
    editing: Option<(Field, String)>,
    /// Значения в окне: в работу и в файл уходят только по «Сохранить».
    size: i32,
    show: u32,
    pos: usize,
    /// Язык: Some(true) — русский, Some(false) — английский, None — как в Windows (пока не выбирали).
    lang: Option<bool>,
    /// Причина последней неудачной записи файла, показывается вместо подсказки.
    error: Option<String>,
    /// Значки окна (маленький и большой): окно их не освобождает, это делаем мы.
    icons: [HICON; 2],
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

fn field_y(f: Field) -> i32 {
    match f {
        Field::Size => Y_SIZE,
        Field::Show => Y_SHOW,
    }
}

fn get(st: &State, f: Field) -> i64 {
    match f {
        Field::Size => st.size as i64,
        Field::Show => st.show as i64,
    }
}

fn step(f: Field) -> i64 {
    match f {
        Field::Size => 1,
        Field::Show => 100,
    }
}

fn set(st: &mut State, f: Field, v: i64) {
    match f {
        Field::Size => st.size = v.clamp(SIZE_MIN as i64, SIZE_MAX as i64) as i32,
        Field::Show => st.show = v.clamp(SHOW_MIN as i64, SHOW_MAX as i64) as u32,
    }
}

/// Есть что сохранять: значения в окне отличаются от рабочих, набрано число или прошлая запись не удалась.
fn dirty(st: &State) -> bool {
    st.size != SIZE.get()
        || st.show != SHOW_MS.get()
        || st.pos != POS_IDX.get()
        || st.lang != crate::lang_setting()
        || st.editing.as_ref().is_some_and(|(_, b)| !b.is_empty())
        || st.error.is_some()
}

/// «Сохранить»: значения из окна — в работу и в файл; не записалось — причина в окне.
fn save(st: &mut State) {
    commit(st);
    SIZE.set(st.size);
    SHOW_MS.set(st.show);
    POS_IDX.set(st.pos);
    if st.lang != crate::lang_setting() {
        crate::set_language(st.lang);
        unsafe { SetWindowTextW(st.hwnd, wide(crate::tr("Signifer — настройки", "Signifer settings")).as_ptr()) };
    }
    st.error = save_settings().err().map(|e| {
        let why = match e.kind() {
            std::io::ErrorKind::PermissionDenied => crate::tr("нет прав на запись файла", "no permission to write the file").to_string(),
            _ if e.to_string() == "APPDATA" => crate::tr("не задана папка APPDATA", "APPDATA is not set").to_string(),
            _ => e.to_string(),
        };
        format!("{} {why}", crate::tr("Не удалось сохранить:", "Could not save:"))
    });
}

fn lang_rect(dpi: u32) -> RECT {
    lrect(stepper_x(), Y_LANG, STEP_W, ROW_H, dpi)
}

/// Язык, который показан в поле: выбранный в окне, а пока не выбирали — текущий.
fn shown_lang(st: &State) -> bool {
    st.lang.unwrap_or_else(|| crate::tr("ru", "en") == "ru")
}

/// Выпадающий список под полем языка; возвращает выбор или None, если закрыли мимо.
unsafe fn lang_menu(hwnd: HWND, current: bool) -> Option<bool> {
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let r = lang_rect(dpi);
        let mut pt = POINT { x: r.left, y: r.bottom };
        ClientToScreen(hwnd, &mut pt);
        let menu = CreatePopupMenu();
        for (id, ru, name) in [(1usize, true, "Русский"), (2, false, "English")] {
            let flags = MF_STRING | if ru == current { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(menu, flags, id, wide(name).as_ptr());
        }
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_LEFTBUTTON, pt.x, pt.y, 0, hwnd, null());
        DestroyMenu(menu);
        match cmd {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}

fn save_rect(dpi: u32) -> RECT {
    lrect(W - PAD - SAVE_W, Y_FOOT, SAVE_W, ROW_H, dpi)
}

/// Текст из буфера обмена, если там есть текст.
unsafe fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let mut out = None;
        let h = GetClipboardData(13 /* CF_UNICODETEXT */);
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

/// Число с единицей через узкий неразрывный пробел (U+202F).
fn format(f: Field, v: i64) -> String {
    match f {
        Field::Size => format!("{v}\u{202F}px"),
        Field::Show => format!("{v}\u{202F}{}", crate::tr("мс", "ms")),
    }
}

fn lrect(x: i32, y: i32, w: i32, h: i32, dpi: u32) -> RECT {
    RECT { left: scale(x, dpi), top: scale(y, dpi), right: scale(x + w, dpi), bottom: scale(y + h, dpi) }
}

fn stepper_x() -> i32 {
    W - PAD - STEP_W
}

fn cell_rect(i: usize, dpi: u32) -> RECT {
    let (dx, dy, _, _) = POSITIONS[i];
    let gx = (W - GRID_W) / 2;
    lrect(gx + (dx + 1) * (CELL_W + CELL_GAP), Y_GRID + (dy + 1) * (CELL_H + CELL_GAP), CELL_W, CELL_H, dpi)
}

fn inside(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn hit(x: i32, y: i32, dpi: u32) -> Hit {
    for f in [Field::Size, Field::Show] {
        let fy = field_y(f);
        let sx = stepper_x();
        if inside(&lrect(sx, fy, BTN_W, ROW_H, dpi), x, y) {
            return Hit::Minus(f);
        }
        if inside(&lrect(sx + STEP_W - BTN_W, fy, BTN_W, ROW_H, dpi), x, y) {
            return Hit::Plus(f);
        }
        if inside(&lrect(sx + BTN_W, fy, STEP_W - 2 * BTN_W, ROW_H, dpi), x, y) {
            return Hit::Value(f);
        }
    }
    for i in 0..POSITIONS.len() {
        if inside(&cell_rect(i, dpi), x, y) {
            return Hit::Pos(i);
        }
    }
    if inside(&lang_rect(dpi), x, y) {
        return Hit::Lang;
    }
    if inside(&save_rect(dpi), x, y) {
        return Hit::Save;
    }
    Hit::None
}

// ---------- тема и акцент Windows ----------

pub(crate) unsafe fn reg_dword(key: &str, name: &str) -> Option<u32> {
    unsafe {
        let mut v: u32 = 0;
        let mut size = 4u32;
        let r = RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut v as *mut _ as _, &mut size);
        (r == 0).then_some(v)
    }
}

/// Светлая ли тема приложений Windows.
unsafe fn apps_light() -> bool {
    unsafe { reg_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme") != Some(0) }
}

/// Акцентный цвет как в WinUI: на светлой теме Dark1, на тёмной Light2 (так же берёт topbar).
unsafe fn accent(light: bool) -> COLORREF {
    unsafe {
        let mut pal = [0u8; 32];
        let mut size = pal.len() as u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent").as_ptr(),
            wide("AccentPalette").as_ptr(),
            RRF_RT_REG_BINARY,
            null_mut(),
            pal.as_mut_ptr() as _,
            &mut size,
        );
        if r != 0 {
            return rgb(0x00, 0x78, 0xD7);
        }
        let i = if light { 4 } else { 1 } * 4;
        rgb(pal[i], pal[i + 1], pal[i + 2])
    }
}

// ---------- открытие ----------

pub unsafe fn open() {
    unsafe {
        let existing = ST.with_borrow(|s| s.as_ref().map(|s| s.hwnd));
        if let Some(h) = existing {
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = wide("signifer-settings");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..zeroed()
        };
        RegisterClassW(&wc); // повторная регистрация вернёт ошибку — не страшно
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide(crate::tr("Signifer — настройки", "Signifer settings")).as_ptr(), style,
            0, 0, 100, 100, null_mut(), null_mut(), hinst, null(),
        );
        if hwnd.is_null() {
            return;
        }
        let light = apps_light();
        // Маленький значок — в заголовке окна (цвет по теме приложений), большой — на панели задач и в Alt+Tab.
        let small = crate::make_icon(GetSystemMetrics(SM_CXSMICON), !light);
        let big = crate::make_icon(GetSystemMetrics(SM_CXICON), crate::taskbar_dark());
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        ST.with_borrow_mut(|s| {
            *s = Some(State {
                hwnd,
                dark: !light,
                accent: accent(light),
                hover: Hit::None,
                pressed: Hit::None,
                editing: None,
                size: SIZE.get(),
                show: SHOW_MS.get(),
                pos: POS_IDX.get(),
                lang: crate::lang_setting(),
                error: None,
                icons: [small, big],
            })
        });
        let dark: i32 = (!light) as i32;
        DwmSetWindowAttribute(hwnd, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, &dark as *const _ as _, 4);

        // Размер под клиентскую область и по центру экрана, где мышь.
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut r = RECT { left: 0, top: 0, right: scale(W, dpi), bottom: scale(H, dpi) };
        AdjustWindowRectExForDpi(&mut r, style, 0, 0, dpi);
        let (ww, wh) = (r.right - r.left, r.bottom - r.top);
        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let wa = mi.rcWork;
        SetWindowPos(hwnd, null_mut(), wa.left + (wa.right - wa.left - ww) / 2, wa.top + (wa.bottom - wa.top - wh) / 2, ww, wh, SWP_NOZORDER);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

/// Сменилась тема или акцентный цвет Windows: перекрасить окно, заголовок и значки сразу.
unsafe fn refresh_theme(hwnd: HWND) {
    unsafe {
        let light = apps_light();
        let small = crate::make_icon(GetSystemMetrics(SM_CXSMICON), !light);
        let big = crate::make_icon(GetSystemMetrics(SM_CXICON), crate::taskbar_dark());
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        let old = ST.with_borrow_mut(|s| {
            s.as_mut().map(|st| {
                st.dark = !light;
                st.accent = accent(light);
                std::mem::replace(&mut st.icons, [small, big])
            })
        });
        for i in old.into_iter().flatten() {
            DestroyIcon(i);
        }
        let dark: i32 = (!light) as i32;
        DwmSetWindowAttribute(hwnd, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, &dark as *const _ as _, 4);
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        InvalidateRect(hwnd, null(), 0);
    }
}

// ---------- рисование ----------

struct Palette {
    bg: COLORREF,
    card: COLORREF,
    card_hover: COLORREF,
    card_pressed: COLORREF,
    border: COLORREF,
    text: COLORREF,
    dim: COLORREF,
    error: COLORREF,
    /// Надпись на кнопке акцентного цвета.
    on_accent: COLORREF,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: rgb(0x20, 0x20, 0x20),
            card: rgb(0x2D, 0x2D, 0x2D),
            card_hover: rgb(0x36, 0x36, 0x36),
            card_pressed: rgb(0x29, 0x29, 0x29),
            border: rgb(0x3A, 0x3A, 0x3A),
            text: rgb(0xFF, 0xFF, 0xFF),
            dim: rgb(0xA0, 0xA0, 0xA0),
            error: rgb(0xFF, 0x99, 0xA4),
            on_accent: rgb(0x00, 0x00, 0x00),
        }
    } else {
        Palette {
            bg: rgb(0xF3, 0xF3, 0xF3),
            card: rgb(0xFF, 0xFF, 0xFF),
            card_hover: rgb(0xF6, 0xF6, 0xF6),
            card_pressed: rgb(0xEE, 0xEE, 0xEE),
            border: rgb(0xDC, 0xDC, 0xDC),
            text: rgb(0x1A, 0x1A, 0x1A),
            dim: rgb(0x60, 0x60, 0x60),
            error: rgb(0xC4, 0x2B, 0x1C),
            on_accent: rgb(0xFF, 0xFF, 0xFF),
        }
    }
}

unsafe fn round_rect(hdc: HDC, r: &RECT, fill: COLORREF, line: COLORREF, width: i32, radius: i32) {
    unsafe {
        let br = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, width, line);
        let ob = SelectObject(hdc, br);
        let op = SelectObject(hdc, pen);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(br);
        DeleteObject(pen);
    }
}

unsafe fn text(hdc: HDC, s: &str, r: &RECT, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
    unsafe {
        SetTextColor(hdc, color);
        let t = wide(s);
        let mut rr = *r;
        DrawTextW(hdc, t.as_ptr(), -1, &mut rr, flags | DT_SINGLELINE | DT_VCENTER);
    }
}

unsafe fn font(px: i32, weight: i32) -> HFONT {
    unsafe { CreateFontW(-px, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr()) }
}

/// Стрелка курсора мыши в центре схемы.
unsafe fn draw_pointer(hdc: HDC, cx: i32, cy: i32, dpi: u32, fill: COLORREF, line: COLORREF) {
    unsafe {
        // Контур стрелки в логических пикселях, остриё — в (0, 0).
        let pts = [(0, 0), (0, 17), (4, 13), (7, 20), (10, 19), (7, 12), (12, 12)];
        let ox = cx - scale(5, dpi);
        let oy = cy - scale(10, dpi);
        let p: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x: ox + scale(x, dpi), y: oy + scale(y, dpi) }).collect();
        let br = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, scale(1, dpi).max(1), line);
        let ob = SelectObject(hdc, br);
        let op = SelectObject(hdc, pen);
        Polygon(hdc, p.as_ptr(), p.len() as i32);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(br);
        DeleteObject(pen);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        // Двойная буферизация — без мерцания.
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w.max(1), h.max(1));
        let old_bmp = SelectObject(mem, bmp);
        let dpi = GetDpiForWindow(hwnd).max(96);
        ST.with_borrow(|s| {
            let Some(st) = s.as_ref() else { return };
            let p = palette(st.dark);
            let s_ = |v: i32| scale(v, dpi);
            let radius = s_(8);

            let bg = CreateSolidBrush(p.bg);
            FillRect(mem, &rc, bg);
            DeleteObject(bg);
            SetBkMode(mem, TRANSPARENT as _);
            let normal = font(s_(14), 400);
            let semibold = font(s_(14), 600);
            let glyph = font(s_(18), 400);
            let old_font = SelectObject(mem, normal);

            // Два числовых поля: подпись слева, справа — [−] значение [+].
            for (f, label) in [(Field::Size, crate::tr("Размер флажка", "Flag size")), (Field::Show, crate::tr("Сколько показывать", "Display time"))] {
                let y = field_y(f);
                SelectObject(mem, normal);
                text(mem, label, &lrect(PAD, y, W - PAD * 2 - STEP_W, ROW_H, dpi), p.text, DT_LEFT);
                let sx = stepper_x();
                let whole = lrect(sx, y, STEP_W, ROW_H, dpi);
                let editing = st.editing.as_ref().filter(|(ef, _)| *ef == f);
                let (line, lw) = if editing.is_some() { (st.accent, s_(2)) } else { (p.border, 1) };
                round_rect(mem, &whole, p.card, line, lw, radius);
                for (hitv, bx, g) in [(Hit::Minus(f), sx, "−"), (Hit::Plus(f), sx + STEP_W - BTN_W, "+")] {
                    let br = lrect(bx, y, BTN_W, ROW_H, dpi);
                    let inner = RECT { left: br.left + s_(3), top: br.top + s_(3), right: br.right - s_(3), bottom: br.bottom - s_(3) };
                    let fill = if st.pressed == hitv { p.card_pressed } else if st.hover == hitv { p.card_hover } else { p.card };
                    if fill != p.card {
                        round_rect(mem, &inner, fill, fill, 1, s_(4));
                    }
                    SelectObject(mem, glyph);
                    text(mem, g, &br, p.text, DT_CENTER);
                }
                SelectObject(mem, normal);
                let value = match editing {
                    Some((_, buf)) => format!("{buf}|"),
                    None => format(f, get(st, f)),
                };
                text(mem, &value, &lrect(sx + BTN_W, y, STEP_W - 2 * BTN_W, ROW_H, dpi), p.text, DT_CENTER);
            }

            // Язык: выпадающий список — поле с названием языка и стрелкой вниз.
            SelectObject(mem, normal);
            text(mem, crate::tr("Язык", "Language"), &lrect(PAD, Y_LANG, W - PAD * 2 - STEP_W, ROW_H, dpi), p.text, DT_LEFT);
            let lr = lang_rect(dpi);
            let fill = if st.pressed == Hit::Lang { p.card_pressed } else if st.hover == Hit::Lang { p.card_hover } else { p.card };
            round_rect(mem, &lr, fill, p.border, 1, radius);
            let name = if shown_lang(st) { "Русский" } else { "English" };
            text(mem, name, &RECT { left: lr.left + s_(12), ..lr }, p.text, DT_LEFT);
            let chevron = CreateFontW(-s_(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe MDL2 Assets").as_ptr());
            SelectObject(mem, chevron);
            text(mem, "\u{E70D}", &RECT { right: lr.right - s_(12), ..lr }, p.dim, DT_RIGHT);
            SelectObject(mem, normal);
            DeleteObject(chevron);

            // Схема расположения: в центре курсор мыши, вокруг 8 мест для флажка.
            SelectObject(mem, semibold);
            text(mem, crate::tr("Где показывать флажок", "Flag position"), &lrect(PAD, Y_POS_LABEL, W - PAD * 2, 20, dpi), p.text, DT_LEFT);
            let lang = (GetKeyboardLayout(0) as usize & 0xffff) as u16;
            for i in 0..POSITIONS.len() {
                let r = cell_rect(i, dpi);
                let selected = st.pos == i;
                let fill = if st.pressed == Hit::Pos(i) { p.card_pressed } else if st.hover == Hit::Pos(i) { p.card_hover } else { p.card };
                if selected {
                    round_rect(mem, &r, fill, st.accent, s_(2), radius);
                } else {
                    round_rect(mem, &r, fill, p.border, 1, radius);
                }
                // Мини-флажок: у выбранного — настоящий флаг раскладки, у остальных — пустой контур.
                let (fw, fh) = (s_(24), s_(16));
                let fx = (r.left + r.right - fw) / 2;
                let fy = (r.top + r.bottom - fh) / 2;
                if selected {
                    let mut prev: POINT = zeroed();
                    SetViewportOrgEx(mem, fx, fy, &mut prev);
                    draw_flag(mem, fw, fh, lang);
                    SetViewportOrgEx(mem, prev.x, prev.y, null_mut());
                    let frame = CreateSolidBrush(p.border);
                    FrameRect(mem, &RECT { left: fx, top: fy, right: fx + fw, bottom: fy + fh }, frame);
                    DeleteObject(frame);
                } else {
                    round_rect(mem, &RECT { left: fx, top: fy, right: fx + fw, bottom: fy + fh }, fill, p.border, 1, s_(2));
                }
            }
            let gx = (W - GRID_W) / 2;
            let center = lrect(gx + CELL_W + CELL_GAP, Y_GRID + CELL_H + CELL_GAP, CELL_W, CELL_H, dpi);
            draw_pointer(mem, (center.left + center.right) / 2, (center.top + center.bottom) / 2, dpi, p.text, p.bg);

            // Подсказка или причина, по которой не удалось сохранить.
            SelectObject(mem, normal);
            let hint = lrect(PAD, Y_HINT, W - PAD * 2, 20, dpi);
            match &st.error {
                Some(e) => text(mem, e, &hint, p.error, DT_LEFT | DT_END_ELLIPSIS),
                None => text(mem, crate::tr("Esc — закрыть без сохранения.", "Esc closes without saving."), &hint, p.dim, DT_LEFT),
            }

            // Внизу: версия слева, «Сохранить» справа (неактивна, пока сохранять нечего).
            let version = format!("{} {}", crate::tr("Версия", "Version"), env!("CARGO_PKG_VERSION"));
            text(mem, &version, &lrect(PAD, Y_FOOT, W - PAD * 3 - SAVE_W, ROW_H, dpi), p.dim, DT_LEFT);
            let br = save_rect(dpi);
            if dirty(st) {
                let fill = if st.pressed == Hit::Save { p.card_pressed } else { st.accent };
                let label = if st.pressed == Hit::Save { p.text } else { p.on_accent };
                round_rect(mem, &br, fill, fill, 1, radius);
                SelectObject(mem, semibold);
                text(mem, crate::tr("Сохранить", "Save"), &br, label, DT_CENTER);
            } else {
                round_rect(mem, &br, p.card, p.border, 1, radius);
                SelectObject(mem, semibold);
                text(mem, crate::tr("Сохранить", "Save"), &br, p.dim, DT_CENTER);
            }

            SelectObject(mem, old_font);
            DeleteObject(normal);
            DeleteObject(semibold);
            DeleteObject(glyph);
        });
        BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

// ---------- ввод ----------

/// Закончить ввод числа: применить набранное (с ограничением по диапазону).
fn commit(st: &mut State) {
    if let Some((f, buf)) = st.editing.take() {
        if let Ok(v) = buf.parse::<i64>() {
            set(st, f, v);
        }
    }
}

fn press(st: &mut State, h: Hit) {
    match h {
        Hit::Minus(f) => {
            commit(st);
            set(st, f, get(st, f) - step(f));
        }
        Hit::Plus(f) => {
            commit(st);
            set(st, f, get(st, f) + step(f));
        }
        Hit::Value(f) => {
            if st.editing.as_ref().map(|e| e.0) != Some(f) {
                commit(st);
                st.editing = Some((f, String::new()));
            }
        }
        Hit::Pos(i) => {
            commit(st);
            st.pos = i;
        }
        // Список открывается в обработчике щелчка, вне заимствования состояния.
        Hit::Lang => commit(st),
        Hit::Save => {
            if dirty(st) {
                save(st);
            }
        }
        Hit::None => commit(st),
    }
}

fn xy(lp: LPARAM) -> (i32, i32) {
    ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let with = |f: &mut dyn FnMut(&mut State)| {
            ST.with_borrow_mut(|s| {
                if let Some(st) = s.as_mut() {
                    f(st)
                }
            });
            InvalidateRect(hwnd, null(), 0);
        };
        match msg {
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let (x, y) = xy(lp);
                let h = hit(x, y, dpi);
                let changed = ST.with_borrow_mut(|s| {
                    s.as_mut().is_some_and(|st| {
                        let c = st.hover != h;
                        st.hover = h;
                        c
                    })
                });
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
                // Уход мыши из окна — снять подсветку.
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
                let cursor = if matches!(h, Hit::Value(_)) { IDC_IBEAM } else if h == Hit::None { IDC_ARROW } else { IDC_HAND };
                SetCursor(LoadCursorW(null_mut(), cursor));
                0
            }
            WM_SETCURSOR => {
                if (lp & 0xFFFF) as u32 == HTCLIENT {
                    1
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_MOUSELEAVE => {
                with(&mut |st| st.hover = Hit::None);
                0
            }
            WM_LBUTTONDOWN => {
                let (x, y) = xy(lp);
                let h = hit(x, y, dpi);
                with(&mut |st| {
                    st.pressed = h;
                    press(st, h);
                });
                // Выпадающий список языка: меню модальное, поэтому вне `with`.
                if h == Hit::Lang {
                    let current = ST.with_borrow(|s| s.as_ref().map(shown_lang)).unwrap_or(true);
                    let choice = lang_menu(hwnd, current);
                    with(&mut |st| {
                        st.pressed = Hit::None;
                        if let Some(ru) = choice {
                            st.lang = Some(ru);
                        }
                    });
                }
                // Зажатые − и + повторяют шаг.
                if matches!(h, Hit::Minus(_) | Hit::Plus(_)) {
                    SetCapture(hwnd);
                    SetTimer(hwnd, TIMER_REPEAT, 400, None);
                }
                0
            }
            WM_LBUTTONUP => {
                KillTimer(hwnd, TIMER_REPEAT);
                ReleaseCapture();
                with(&mut |st| st.pressed = Hit::None);
                0
            }
            WM_TIMER if wp == TIMER_REPEAT => {
                SetTimer(hwnd, TIMER_REPEAT, 60, None);
                with(&mut |st| {
                    let h = st.pressed;
                    if matches!(h, Hit::Minus(_) | Hit::Plus(_)) && st.hover == h {
                        press(st, h);
                    }
                });
                0
            }
            WM_MOUSEWHEEL => {
                // Колесо над числовым полем меняет значение.
                let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                ScreenToClient(hwnd, &mut pt);
                let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
                if let Hit::Minus(f) | Hit::Plus(f) | Hit::Value(f) = hit(pt.x, pt.y, dpi) {
                    with(&mut |st| {
                        commit(st);
                        set(st, f, get(st, f) + step(f) * delta.signum() as i64);
                    });
                }
                0
            }
            WM_CHAR => {
                let ch = wp as u32;
                // Ctrl+V: вставка принимается, только если в буфере одни цифры и в поле их будет не больше 5.
                let clip = if ch == 0x16 { clipboard_text(hwnd) } else { None };
                with(&mut |st| {
                    if let Some((_, buf)) = st.editing.as_mut() {
                        match ch {
                            0x30..=0x39 if buf.len() < 5 => buf.push(char::from_u32(ch).unwrap_or('0')),
                            0x08 => {
                                buf.pop();
                            }
                            0x16 => {
                                if let Some(t) = clip.as_deref().map(str::trim) {
                                    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && buf.len() + t.len() <= 5 {
                                        buf.push_str(t);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                });
                0
            }
            WM_KEYDOWN => {
                let vk = wp as u16;
                let mut close = false;
                with(&mut |st| match vk {
                    VK_RETURN | VK_TAB => commit(st),
                    VK_ESCAPE => {
                        if st.editing.take().is_none() {
                            close = true;
                        }
                    }
                    VK_UP | VK_DOWN => {
                        if let Some((f, _)) = st.editing.as_ref().map(|e| (e.0, ())) {
                            commit(st);
                            let d = if vk == VK_UP { 1 } else { -1 };
                            set(st, f, get(st, f) + step(f) * d);
                            // Ввод продолжается с новым значением — его видно в поле.
                            st.editing = Some((f, get(st, f).to_string()));
                        }
                    }
                    _ => {}
                });
                if close {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_INPUTLANGCHANGE => {
                // Сменили раскладку — флажок в схеме перерисовать.
                InvalidateRect(hwnd, null(), 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KILLFOCUS => {
                with(&mut |st| commit(st));
                0
            }
            WM_SETTINGCHANGE | 0x0320 /* WM_DWMCOLORIZATIONCOLORCHANGED */ => {
                refresh_theme(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DESTROY => {
                // Несохранённое пропадает вместе с окном.
                let icons = ST.with_borrow_mut(|s| s.take().map(|st| st.icons));
                for i in icons.into_iter().flatten() {
                    DestroyIcon(i);
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
