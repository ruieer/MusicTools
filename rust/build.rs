//! Привязывает icon.ico из корня репозитория к exe (значок в проводнике и на панели задач).

fn main() {
    println!("cargo:rerun-if-changed=../icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    // Прямые слэши: rc/windres не понимают обратные и префикс `\\?\`.
    let icon = manifest
        .join("../icon.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    let rc = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("music_tools.rc");
    std::fs::write(&rc, format!("1 ICON \"{icon}\"\n")).expect("временный .rc записан");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("ресурсы с иконкой встроены");
}
