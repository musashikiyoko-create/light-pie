use std::env;
use std::fs;
use std::path::PathBuf;

/// Embeds `assets/lightpie.ico` into the Windows executable as resource ID 1
/// (`RT_GROUP_ICON` + `RT_ICON`s) by writing a standard Win32 `.res` file with
/// zero external dependencies or SDK tool lookups.
fn main() {
    println!("cargo:rerun-if-changed=assets/lightpie.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let ico = fs::read("assets/lightpie.ico").expect("failed to read assets/lightpie.ico");
    assert!(ico.len() >= 6, "invalid .ico file");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(count > 0 && ico.len() >= 6 + count * 16, "truncated .ico header");

    let mut res: Vec<u8> = Vec::with_capacity(ico.len() + 512);

    // 32-byte standard empty Win32 .res header
    write_res_entry(&mut res, 0, 0, 0, 0, &[]);

    let mut grp: Vec<u8> = Vec::with_capacity(6 + count * 14);
    grp.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    grp.extend_from_slice(&1u16.to_le_bytes()); // idType = icon
    grp.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let off = 6 + i * 16;
        let entry = &ico[off..off + 16];
        let img_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let img_off = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        assert!(img_off + img_size <= ico.len(), "truncated .ico image frame");

        let icon_id = (i + 1) as u16;
        // RT_ICON = 3
        write_res_entry(&mut res, 3, icon_id, 0x1030, 0x0409, &ico[img_off..img_off + img_size]);

        // GRPICONDIRENTRY: first 12 bytes of ICONDIRENTRY + u16 nId
        grp.extend_from_slice(&entry[0..12]);
        grp.extend_from_slice(&icon_id.to_le_bytes());
    }

    // RT_GROUP_ICON = 14, resource ID = 1 (primary application icon)
    write_res_entry(&mut res, 14, 1, 0x1030, 0x0409, &grp);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let res_path = out_dir.join("lightpie_icon.res");
    fs::write(&res_path, &res).expect("failed to write lightpie_icon.res");

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn write_res_entry(
    out: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    mem_flags: u16,
    lang_id: u16,
    data: &[u8],
) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Numeric TYPE prefix
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Numeric NAME prefix
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&lang_id.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}
