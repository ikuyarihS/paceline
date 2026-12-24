//! Gives PacelineApp.exe what Windows shows of a program: its icon (ui/app.ico), its version, and a manifest (no admin
//! rights, sharp on every screen scale). Written as the linker's own object format: the GNU toolchain has no resource
//! compiler of its own.
use std::path::PathBuf;

const ICON: u32 = 3;
const GROUP_ICON: u32 = 14;
const VERSION: u32 = 16;
const MANIFEST: u32 = 24;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=ui/app.ico");
    println!("cargo:rustc-check-cfg=cfg(never)");
    let get = |k: &str| std::env::var(k).unwrap_or_default();
    if get("CARGO_CFG_TARGET_OS") != "windows" || get("CARGO_CFG_TARGET_ENV") != "gnu" || get("CARGO_CFG_TARGET_ARCH") != "x86_64" {
        return;
    }
    let ico = std::fs::read("ui/app.ico").expect("ui/app.ico");
    let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut res: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    // the group: the file's own directory, with each picture's number in place of its offset
    let mut group = ico[..6].to_vec();
    for i in 0..n {
        let e = &ico[6 + i * 16..22 + i * 16];
        let at = |o: usize| u32::from_le_bytes([e[o], e[o + 1], e[o + 2], e[o + 3]]) as usize;
        res.push((ICON, i as u32 + 1, ico[at(12)..at(12) + at(8)].to_vec()));
        group.extend(&e[..12]);
        group.extend((i as u16 + 1).to_le_bytes());
    }
    res.push((GROUP_ICON, 1, group));
    res.push((VERSION, 1, version(&get("CARGO_PKG_VERSION"))));
    res.push((MANIFEST, 1, MANIFEST_XML.as_bytes().to_vec()));
    let out = PathBuf::from(get("OUT_DIR")).join("app.res.o");
    std::fs::write(&out, object(&res)).expect("app.res.o");
    println!("cargo:rustc-link-arg-bin=PacelineApp={}", out.display());
}

const MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness></windowsSettings></application>
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
</assembly>
"#;

/// VS_VERSIONINFO: the version's numbers and the texts of the Details tab.
fn version(v: &str) -> Vec<u8> {
    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect()
    }
    /// A block: its length, its value's length, text or not, its name, its value, its children.
    fn block(name: &str, value: &[u8], text: bool, kids: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![0u8; 6];
        b.extend(wide(name));
        let pad = |b: &mut Vec<u8>| while b.len() % 4 != 0 { b.push(0) };
        pad(&mut b);
        b.extend(value);
        for k in kids {
            pad(&mut b);
            b.extend(k);
        }
        let len = b.len() as u16;
        b[..2].copy_from_slice(&len.to_le_bytes());
        b[2..4].copy_from_slice(&((value.len() / if text { 2 } else { 1 }) as u16).to_le_bytes());
        b[4..6].copy_from_slice(&(text as u16).to_le_bytes());
        b
    }
    let mut p = v.split('-').next().unwrap_or("").split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    let (a, b, c) = (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0));
    let num = [a << 16 | b, c << 16];
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, num[0], num[1], num[0], num[1], 0x3f, 0, 0x0004_0004, 1, 0, 0, 0].iter().flat_map(|x: &u32| x.to_le_bytes()).collect();
    let texts: Vec<Vec<u8>> = [("ProductName", "Paceline"), ("FileDescription", "Paceline"), ("ProductVersion", v), ("FileVersion", v), ("InternalName", "PacelineApp"), ("OriginalFilename", "PacelineApp.exe"), ("LegalCopyright", "MIT license")].iter().map(|(k, t)| block(k, &wide(t), true, &[])).collect();
    let table = block("040904b0", &[], true, &texts);
    let trans = block("Translation", &[0x09, 0x04, 0xb0, 0x04], false, &[]);
    block("VS_VERSION_INFO", &fixed, false, &[block("StringFileInfo", &[], true, &[table]), block("VarFileInfo", &[], true, &[trans])])
}

/// A COFF object with one .rsrc section: type, number, language, data. Every data entry holds an address, so each has a
/// relocation against the section itself.
fn object(res: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut types: Vec<u32> = res.iter().map(|r| r.0).collect();
    types.dedup();
    let dir = |n: usize| -> Vec<u8> { [vec![0u8; 14], (n as u16).to_le_bytes().to_vec()].concat() };
    let root = 16 + 8 * types.len();
    let names: usize = types.iter().map(|t| 16 + 8 * res.iter().filter(|r| r.0 == *t).count()).sum();
    let (langs, entries) = (root + names, root + names + 24 * res.len());
    let mut data = entries + 16 * res.len();
    let (mut a, mut b, mut c, mut e, mut d, mut rel) = (dir(types.len()), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut at = root;
    let mut i = 0;
    for t in &types {
        let own: Vec<_> = res.iter().filter(|r| r.0 == *t).collect();
        a.extend(t.to_le_bytes());
        a.extend((at as u32 | 1 << 31).to_le_bytes());
        at += 16 + 8 * own.len();
        b.extend(dir(own.len()));
        for r in own {
            b.extend(r.1.to_le_bytes());
            b.extend(((langs + 24 * i) as u32 | 1 << 31).to_le_bytes());
            c.extend(dir(1));
            c.extend(1033u32.to_le_bytes());
            c.extend(((entries + 16 * i) as u32).to_le_bytes());
            rel.push((entries + 16 * i) as u32);
            e.extend((data as u32).to_le_bytes());
            e.extend((r.2.len() as u32).to_le_bytes());
            e.extend([0u8; 8]);
            d.extend(&r.2);
            d.resize(d.len().next_multiple_of(8), 0);
            data = entries + 16 * res.len() + d.len();
            i += 1;
        }
    }
    let raw = [a, b, c, e, d].concat();
    let (raw_at, rel_at) = (60u32, 60 + raw.len() as u32);
    let mut o = Vec::new();
    o.extend(0x8664u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend((rel_at + 10 * rel.len() as u32).to_le_bytes());
    o.extend(1u32.to_le_bytes());
    o.extend([0u8; 4]);
    o.extend(b".rsrc\0\0\0");
    o.extend([0u8; 8]);
    o.extend((raw.len() as u32).to_le_bytes());
    o.extend(raw_at.to_le_bytes());
    o.extend(rel_at.to_le_bytes());
    o.extend([0u8; 4]);
    o.extend((rel.len() as u16).to_le_bytes());
    o.extend([0u8; 2]);
    o.extend(0x4030_0040u32.to_le_bytes()); // initialized data, 4-byte aligned, readable
    o.extend(&raw);
    for r in rel {
        o.extend(r.to_le_bytes());
        o.extend(0u32.to_le_bytes());
        o.extend(3u16.to_le_bytes()); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend(b".rsrc\0\0\0");
    o.extend(0u32.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(0u16.to_le_bytes());
    o.extend([3, 0]);
    o.extend(4u32.to_le_bytes());
    o
}
