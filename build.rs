// Вшивает assets/signifer.ico в exe как значок программы (его показывают Проводник и ярлыки).
// Компилятора ресурсов (windres, rc) в тулчейне нет, поэтому объект COFF с секцией .rsrc
// собирается здесь вручную — так же, как его пишет windres, — и передаётся компоновщику.

use std::path::PathBuf;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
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

fn main() {
    let ico_path = "assets/signifer.ico";
    println!("cargo:rerun-if-changed={ico_path}");
    println!("cargo:rerun-if-changed=build.rs");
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

    // Раскладка секции: корень → тип → номер → язык → запись данных → сами данные.
    let n = count;
    let root = 0usize;
    let type_icon = root + 16 + 2 * 8;
    let type_group = type_icon + 16 + n * 8;
    let lang_icons = type_group + 16 + 8; // n каталогов языка по 24 байта
    let lang_group = lang_icons + n * 24;
    let data_entries = lang_group + 24; // n + 1 записей по 16 байт
    let mut data_off = data_entries + (n + 1) * 16;
    let mut blobs: Vec<(usize, &[u8])> = Vec::new();
    for img in images.iter().copied().chain(std::iter::once(&group[..])) {
        data_off = (data_off + 7) & !7;
        blobs.push((data_off, img));
        data_off += img.len();
    }
    const SUBDIR: u32 = 0x8000_0000;

    let mut s = Vec::new();
    dir_header(&mut s, 2);
    u32le(&mut s, RT_ICON);
    u32le(&mut s, SUBDIR | type_icon as u32);
    u32le(&mut s, RT_GROUP_ICON);
    u32le(&mut s, SUBDIR | type_group as u32);

    dir_header(&mut s, n as u16);
    for i in 0..n {
        u32le(&mut s, (i + 1) as u32);
        u32le(&mut s, SUBDIR | (lang_icons + i * 24) as u32);
    }
    dir_header(&mut s, 1);
    u32le(&mut s, 1);
    u32le(&mut s, SUBDIR | lang_group as u32);

    for i in 0..=n {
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
