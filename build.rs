use std::process::Command;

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

    config.include(format!("{}/QtCore", qt_include_path));
    config.include(format!("{}/QtGui", qt_include_path));
    config.include(format!("{}/QtQuick", qt_include_path));
    config.include(format!("{}/QtQml", qt_include_path));
    config.include(format!("{}/QtQuickControls2", qt_include_path));
    config.include(format!("{}/QtQmlIntegration", qt_include_path));
    config.include("/usr/include/KF6/KI18n/");
    config.include("/usr/include/KF6/KI18nQml/");
    config.include("/usr/include/KF6/KCoreAddons/");

    println!("cargo:rerun-if-changed=src/settings.rs");
    println!("cargo:rerun-if-changed=po");
    println!("cargo:rustc-link-lib=Qt6QuickControls2");
    println!("cargo:rustc-link-lib=KF6I18n");
    println!("cargo:rustc-link-lib=KF6I18nQml");
    println!("cargo:rustc-link-lib=KF6CoreAddons");

    config.include(&qt_include_path).build("src/main.rs");
}
