// Поле ли под щелчком: спрашиваем приложение через специальные возможности Windows (MSAA).
// Курсор-палочка в браузерах и Electron стоит над любым текстом, а каретка в Telegram и Slack
// живёт в поле сообщения постоянно — поэтому смотрим, что именно под точкой щелчка.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Accessibility::{AccessibleObjectFromPoint, AccessibleObjectFromWindow};

const IID_IACCESSIBLE: GUID = GUID::from_u128(0x618736e0_3c3d_11cf_810c_00aa00389b71);

const VT_EMPTY: u16 = 0;
const VT_I4: u16 = 3;

pub const ROLE_TEXT: i32 = 0x2A; // ROLE_SYSTEM_TEXT — поле ввода
pub const ROLE_DOCUMENT: i32 = 0x0F; // ROLE_SYSTEM_DOCUMENT
pub const ROLE_COMBOBOX: i32 = 0x2E; // ROLE_SYSTEM_COMBOBOX
pub const STATE_READONLY: u32 = 0x40;

/// VARIANT на x64: 24 байта, значение — с 8-го байта.
#[repr(C)]
#[derive(Clone, Copy)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    val: [u64; 2],
}

impl Variant {
    fn self_id() -> Self {
        Variant { vt: VT_I4, reserved: [0; 3], val: [0; 2] }
    }
    fn empty() -> Self {
        Variant { vt: VT_EMPTY, reserved: [0; 3], val: [0; 2] }
    }
}

type QueryInterface = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
type Release = unsafe extern "system" fn(*mut c_void) -> u32;
type GetVar = unsafe extern "system" fn(*mut c_void, Variant, *mut Variant) -> i32;

unsafe fn vt(obj: *mut c_void, i: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(i) }
}

unsafe fn release(obj: *mut c_void) {
    unsafe {
        let f: Release = std::mem::transmute(vt(obj, 2));
        f(obj);
    }
}

/// Роль и состояние элемента (child — CHILDID_SELF или номер простого потомка).
unsafe fn role_state(acc: *mut c_void, child: Variant) -> Option<(i32, u32)> {
    unsafe {
        let get_role: GetVar = std::mem::transmute(vt(acc, 13));
        let get_state: GetVar = std::mem::transmute(vt(acc, 14));
        let mut role = Variant::empty();
        let mut state = Variant::empty();
        if get_role(acc, child, &mut role) < 0 || role.vt != VT_I4 {
            return None;
        }
        let st = if get_state(acc, child, &mut state) >= 0 && state.vt == VT_I4 { state.val[0] as u32 } else { 0 };
        Some((role.val[0] as u32 as i32, st))
    }
}

const ROLE_WINDOW: i32 = 0x09;
const ROLE_CLIENT: i32 = 0x0A;
/// Роли, которые точно не поле ввода: строка заголовка, меню, полоса прокрутки, панель инструментов,
/// ссылка, элемент списка, элемент дерева, вкладка, кнопки, флажки и переключатели.
const NOT_A_FIELD: [i32; 14] = [0x01, 0x02, 0x03, 0x0B, 0x0C, 0x16, 0x1E, 0x22, 0x24, 0x25, 0x2B, 0x2C, 0x2D, 0x39];

type GetParent = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;

/// Щёлкнули ли по полю ввода: смотрим элемент под точкой щелчка и его родителей до окна.
/// Some(true) — под щелчком текстовое поле (или документ) не «только для чтения»;
/// Some(false) — под щелчком явно не поле: меню, кнопка, ссылка, элемент списка, вкладка;
/// None — по пути только безликие группы и документ (так отвечают Chrome, Electron, VS Code,
/// Telegram), и по этому ответу ничего решить нельзя.
pub unsafe fn editable_at(pt: POINT, trace: &mut String) -> Option<bool> {
    unsafe {
        let mut acc: *mut c_void = null_mut();
        let mut v = Variant::empty();
        if AccessibleObjectFromPoint(pt, &mut acc as *mut _ as _, &mut v as *mut Variant as *mut _) < 0 || acc.is_null() {
            return None;
        }
        let mut child = if v.vt == VT_I4 { Variant { vt: VT_I4, reserved: [0; 3], val: [v.val[0] & 0xFFFF_FFFF, 0] } } else { Variant::self_id() };
        let mut result = None;
        for _ in 0..16 {
            if let Some((role, state)) = role_state(acc, child) {
                trace.push_str(&format!(" [{:X}/{:X}{}]", role, state, if child.val[0] != 0 { "c" } else { "" }));
                if matches!(role, ROLE_WINDOW | ROLE_CLIENT) {
                    break; // дошли до окна
                }
                if matches!(role, ROLE_TEXT | ROLE_COMBOBOX) {
                    result = Some(state & STATE_READONLY == 0);
                    break;
                }
                if NOT_A_FIELD.contains(&role) {
                    result = Some(false);
                    break;
                }
                if role == ROLE_DOCUMENT && state & STATE_READONLY == 0 {
                    // Документ, в котором можно писать (Word и т. п.).
                    result = Some(true);
                    break;
                }
                // Группы, панели, документ «только для чтения» ничего не решают — идём к родителю.
            }
            if child.val[0] != 0 {
                child = Variant::self_id();
                continue;
            }
            let get_parent: GetParent = std::mem::transmute(vt(acc, 7));
            let mut disp: *mut c_void = null_mut();
            if get_parent(acc, &mut disp) != 0 || disp.is_null() {
                break;
            }
            let mut parent: *mut c_void = null_mut();
            let qi: QueryInterface = std::mem::transmute(vt(disp, 0));
            let ok = qi(disp, &IID_IACCESSIBLE, &mut parent) >= 0 && !parent.is_null();
            release(disp);
            if !ok {
                break;
            }
            release(acc);
            acc = parent;
        }
        release(acc);
        result
    }
}

const OBJID_CARET: u32 = 0xFFFF_FFF8; // -8

/// Каретка, которую приложение сообщает через MSAA: (x, y, ширина, высота) на экране.
/// Chrome и Electron отдают её только в полях, где можно печатать.
pub unsafe fn caret(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        if hwnd.is_null() {
            return None;
        }
        let mut acc: *mut c_void = null_mut();
        if AccessibleObjectFromWindow(hwnd, OBJID_CARET, &IID_IACCESSIBLE, &mut acc) < 0 || acc.is_null() {
            return None;
        }
        type AccLocation = unsafe extern "system" fn(*mut c_void, *mut i32, *mut i32, *mut i32, *mut i32, Variant) -> i32;
        let loc: AccLocation = std::mem::transmute(vt(acc, 22));
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        let hr = loc(acc, &mut x, &mut y, &mut w, &mut h, Variant::self_id());
        release(acc);
        (hr == 0 && h > 0 && !(x == 0 && y == 0)).then_some((x, y, w, h))
    }
}
