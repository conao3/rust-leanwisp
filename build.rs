use std::path::{Path, PathBuf};

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn mix(hash: u64, byte: u8) -> u64 {
    (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
}

fn absorb(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash = mix(hash, byte);
    }
    mix(hash, 0xff)
}

fn emit_build_id() {
    let mut files = Vec::new();
    collect_rs(Path::new("src"), &mut files);
    let adapter = PathBuf::from("native/Format.lean");
    if adapter.is_file() {
        files.push(adapter);
    }
    files.extend(
        ["Cargo.lock", "flake.lock", "lean-toolchain"]
            .into_iter()
            .map(PathBuf::from)
            .filter(|path| path.is_file()),
    );
    files.sort();
    let mut hash: u64 = 0xcbf29ce484222325;
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let name = path.to_string_lossy().replace('\\', "/");
        hash = absorb(hash, name.as_bytes());
        let content = std::fs::read(path).unwrap();
        hash = absorb(hash, &(content.len() as u64).to_le_bytes());
        hash = absorb(hash, &content);
    }
    println!("cargo:rustc-env=LEANWISP_BUILD_ID={hash:016x}");
}

fn main() {
    leanfran_build::Builder::new().compile().unwrap();
    emit_build_id();
}
