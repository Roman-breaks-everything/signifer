// Вшивает в exe значок программы (assets/signifer.ico) и сведения о версии из Cargo.toml.
// Компилятора ресурсов (windres, rc) в тулчейне нет, поэтому объект COFF с секцией .rsrc
// собирается здесь вручную — так же, как его пишет windres, — и передаётся компоновщику.

use std::path::PathBuf;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;
const LANG_NEUTRAL: u32 = 0;

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// Заголовок каталога ресурсов: 0 именованных и n записей по номерам.
fn dir_header(v: &mut Vec<u8>, n: u16) {
    u32le(v, 0); // Characteristics
    u32le(v, 0); // TimeDateStamp
    u16le(v, 0); // MajorVersion
    u16le(v, 0); // MinorVersion
    u16le(v, 0); // NumberOfNamedEntries
    u16le(v, n); // NumberOfIdEntries
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(|c| c.to_le_bytes()).collect()
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// Блок VS_VERSIONINFO: длина, длина значения, тип (1 — текст), ключ, значение, вложенные блоки.
fn block(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    u16le(&mut v, 0);
    u16le(&mut v, value_len);
    u16le(&mut v, text as u16);
    v.extend_from_slice(&utf16z(key));
    pad4(&mut v);
    v.extend_from_slice(value);
    for c in children {
        pad4(&mut v);
        v.extend_from_slice(c);
    }
    let n = v.len() as u16;
    v[..2].copy_from_slice(&n.to_le_bytes());
    v
}

fn string(key: &str, value: &str) -> Vec<u8> {
    let val = utf16z(value);
    block(key, &val, (val.len() / 2) as u16, true, &[])
}

fn version_info() -> Vec<u8> {
    let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let (major, minor, patch) = (num("CARGO_PKG_VERSION_MAJOR"), num("CARGO_PKG_VERSION_MINOR"), num("CARGO_PKG_VERSION_PATCH"));
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let ms = major << 16 | minor;
    let ls = patch << 16;
    let mut fixed = Vec::new();
    for x in [0xFEEF04BD, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004 /* VOS_NT_WINDOWS32 */, 1 /* VFT_APP */, 0, 0, 0] {
        u32le(&mut fixed, x);
    }
    let table = block(
        "040904B0",
        &[],
        0,
        true,
        &[
            string("FileDescription", "Signifer"),
            string("FileVersion", &ver),
            string("InternalName", "signifer"),
            string("OriginalFilename", "signifer.exe"),
            string("ProductName", "Signifer"),
            string("ProductVersion", &ver),
        ],
    );
    let strings = block("StringFileInfo", &[], 0, true, &[table]);
    let mut tr = Vec::new();
    u16le(&mut tr, 0x0409);
    u16le(&mut tr, 0x04B0);
    let var = block("Translation", &tr, 4, false, &[]);
    let vars = block("VarFileInfo", &[], 0, true, &[var]);
    block("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[strings, vars])
}

fn main() {
    let ico_path = "assets/signifer.ico";
    println!("cargo:rerun-if-changed={ico_path}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = std::fs::read(ico_path).expect("assets/signifer.ico");

    // Разбор ICO: каждая картинка уходит в отдельный ресурс RT_ICON,
    // а оглавление (GRPICONDIR) — в RT_GROUP_ICON с номером 1.
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut images: Vec<&[u8]> = Vec::new();
    let mut group = Vec::new();
    u16le(&mut group, 0);
    u16le(&mut group, 1);
    u16le(&mut group, count as u16);
    for i in 0..count {
        let e = &ico[6 + i * 16..6 + i * 16 + 16];
        let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        images.push(&ico[off..off + size]);
        group.extend_from_slice(&e[..12]); // ширина, высота, цвета, резерв, плоскости, биты, размер
        u16le(&mut group, (i + 1) as u16); // номер ресурса RT_ICON
    }

    // Сведения о версии (VS_VERSIONINFO): их показывает Проводник в «Свойства → Подробно».
    let version = version_info();

    // Ресурсы по типам, номера типов и ресурсов — по возрастанию, как требует формат.
    let mut icons: Vec<(u32, &[u8])> = images.iter().enumerate().map(|(i, d)| ((i + 1) as u32, *d)).collect();
    let mut types: Vec<(u32, Vec<(u32, &[u8])>)> = Vec::new();
    types.push((RT_ICON, std::mem::take(&mut icons)));
    types.push((RT_GROUP_ICON, vec![(1, &group[..])]));
    types.push((RT_VERSION, vec![(1, &version[..])]));

    // Раскладка секции: корень → тип → номер → язык → запись данных → сами данные.
    let total: usize = types.iter().map(|t| t.1.len()).sum();
    let mut off = 16 + types.len() * 8;
    let mut type_dirs = Vec::new();
    for t in &types {
        type_dirs.push(off);
        off += 16 + t.1.len() * 8;
    }
    let lang_dirs = off; // по каталогу языка (24 байта) на ресурс
    let data_entries = lang_dirs + total * 24; // по записи данных (16 байт) на ресурс
    let mut data_off = data_entries + total * 16;
    let mut blobs: Vec<(usize, &[u8])> = Vec::new();
    for t in &types {
        for (_, d) in &t.1 {
            data_off = (data_off + 7) & !7;
            blobs.push((data_off, d));
            data_off += d.len();
        }
    }
    const SUBDIR: u32 = 0x8000_0000;

    let mut s = Vec::new();
    dir_header(&mut s, types.len() as u16);
    for (t, d) in types.iter().zip(&type_dirs) {
        u32le(&mut s, t.0);
        u32le(&mut s, SUBDIR | *d as u32);
    }
    let mut k = 0;
    for t in &types {
        dir_header(&mut s, t.1.len() as u16);
        for (id, _) in &t.1 {
            u32le(&mut s, *id);
            u32le(&mut s, SUBDIR | (lang_dirs + k * 24) as u32);
            k += 1;
        }
    }
    for i in 0..total {
        dir_header(&mut s, 1);
        u32le(&mut s, LANG_NEUTRAL);
        u32le(&mut s, (data_entries + i * 16) as u32); // лист: запись данных
    }

    // Записи данных: адрес данных — смещение в секции, компоновщик поправит его до RVA.
    let mut relocs = Vec::new();
    for (off, blob) in &blobs {
        relocs.push(s.len() as u32);
        u32le(&mut s, *off as u32);
        u32le(&mut s, blob.len() as u32);
        u32le(&mut s, 0); // CodePage
        u32le(&mut s, 0); // Reserved
    }
    for (off, blob) in &blobs {
        s.resize(*off, 0);
        s.extend_from_slice(blob);
    }
    s.resize((s.len() + 7) & !7, 0);

    // Объект COFF x64: одна секция .rsrc, её поправки и один символ — сама секция.
    let raw_ptr = 20 + 40;
    let reloc_ptr = raw_ptr + s.len();
    let sym_ptr = reloc_ptr + relocs.len() * 10;
    let mut o = Vec::new();
    u16le(&mut o, 0x8664); // IMAGE_FILE_MACHINE_AMD64
    u16le(&mut o, 1);
    u32le(&mut o, 0);
    u32le(&mut o, sym_ptr as u32);
    u32le(&mut o, 1);
    u16le(&mut o, 0);
    u16le(&mut o, 0);

    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); // VirtualSize
    u32le(&mut o, 0); // VirtualAddress
    u32le(&mut o, s.len() as u32);
    u32le(&mut o, raw_ptr as u32);
    u32le(&mut o, reloc_ptr as u32);
    u32le(&mut o, 0);
    u16le(&mut o, relocs.len() as u16);
    u16le(&mut o, 0);
    u32le(&mut o, 0x4000_0040); // INITIALIZED_DATA | MEM_READ

    o.extend_from_slice(&s);
    for r in &relocs {
        u32le(&mut o, *r);
        u32le(&mut o, 0); // символ 0 — .rsrc
        u16le(&mut o, 3); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); // Value
    u16le(&mut o, 1); // SectionNumber
    u16le(&mut o, 0); // Type
    o.push(3); // IMAGE_SYM_CLASS_STATIC
    o.push(0);
    u32le(&mut o, 4); // пустая таблица строк

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("signifer-icon.o");
    std::fs::write(&out, o).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
