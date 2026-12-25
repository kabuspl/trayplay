use std::{env, process::Command};

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();

    Command::new("bash")
        .arg("po/update.sh")
        .current_dir(manifest_dir)
        .status()
        .unwrap();

    let qt_include_path = std::env::var("DEP_QT_INCLUDE_PATH").unwrap();

    let mut config = cpp_build::Config::new();
    for f in std::env::var("DEP_QT_COMPILE_FLAGS")
        .unwrap()
        .split_terminator(";")
    {
        config.flag(f);
    }

    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=po");

    let qt = pkg_config::Config::new()
        .atleast_version("6.0")
        .probe("Qt6QuickControls2")
        .expect("Qt6QuickControls2 not found");

    for path in &qt.include_paths {
        config.include(path);
    }

    println!("cargo:rerun-if-env-changed=KF6_INCLUDE_DIR");
    let kf6 = env::var("KF6_INCLUDE_DIR").unwrap_or_else(|_| "/usr/include/KF6".to_owned());

    for module in ["KI18n", "KI18nQml", "KCoreAddons"] {
        config.include(format!("{kf6}/{module}"));
    }

    for lib in ["KF6I18n", "KF6I18nQml", "KF6CoreAddons"] {
        println!("cargo:rustc-link-lib={lib}");
    }

    config.include(&qt_include_path).build("src/main.rs");
}
