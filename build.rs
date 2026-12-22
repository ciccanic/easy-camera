use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=po");
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let po_dir = manifest_dir.join("po");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("locales");
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir).expect("create locale output directory");

    let mut entries: Vec<_> = fs::read_dir(&po_dir)
        .expect("read po directory")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "po"))
        .collect();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let po_path = entry.path();
        println!("cargo:rerun-if-changed={}", po_path.display());
        let lang = po_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("valid po filename")
            .to_string();
        let dest_dir = out_dir.join(&lang).join("LC_MESSAGES");
        fs::create_dir_all(&dest_dir).expect("create locale language directory");
        let mo_path = dest_dir.join("easy-camera.mo");
        let status = Command::new("msgfmt")
            .arg("--check")
            .arg("--output-file")
            .arg(&mo_path)
            .arg(&po_path)
            .status()
            .unwrap_or_else(|err| panic!("failed to run msgfmt (is gettext installed?): {err}"));
        assert!(
            status.success(),
            "msgfmt failed for {}",
            po_path.display()
        );
    }

    println!(
        "cargo:rustc-env=EASY_CAMERA_BUILD_LOCALEDIR={}",
        out_dir.display()
    );
}
