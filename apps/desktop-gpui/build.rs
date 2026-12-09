use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/windows/sumi.rc");
    println!("cargo:rerun-if-changed=assets/tray/sumi-app.ico");
    println!("cargo:rerun-if-env-changed=SUMI_BUILD_RELEASE_VERSION");
    let release_version = std::env::var("SUMI_BUILD_RELEASE_VERSION").unwrap_or_default();
    let version = if release_version.is_empty() {
        env!("CARGO_PKG_VERSION")
    } else {
        &release_version
    };
    let version = semver::Version::parse(version).expect("invalid Sumi build version");
    println!("cargo:rustc-env=SUMI_RELEASE_VERSION={release_version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Media Foundation 与 MMCSS 不是可再分发的系统组件，二进制因此不带这些 DLL，
    // 而是标记为延迟加载：进程不依赖它们启动，缺失时由 availability 探测关闭对应功能。
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for dll in ["mfplat.dll", "mfreadwrite.dll", "avrt.dll"] {
            println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
        }
        println!("cargo:rustc-link-arg=/DEFAULTLIB:delayimp.lib");
    }

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("Cargo sets CARGO_MANIFEST_DIR for build scripts"),
    );
    let resource_dir = manifest_dir.join("resources/windows");
    let icon_dir = manifest_dir.join("assets/tray");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let (major, minor, patch) = (version.major, version.minor, version.patch);
    assert!(
        [major, minor, patch]
            .iter()
            .all(|&part| u16::try_from(part).is_ok()),
        "Sumi version components must fit Windows VERSIONINFO"
    );
    let product_version = if release_version.is_empty() {
        format!("{version} (development)")
    } else {
        release_version
    };
    std::fs::write(
        out_dir.join("sumi-version.h"),
        format!(
            "#define SUMI_FILE_VERSION {major},{minor},{patch},0\n\
             #define SUMI_FILE_VERSION_TEXT \"{major}.{minor}.{patch}.0\"\n\
             #define SUMI_PRODUCT_VERSION \"{product_version}\"\n"
        ),
    )
    .expect("write Sumi version resource header");

    embed_resource::compile(
        resource_dir.join("sumi.rc"),
        embed_resource::ParamsIncludeDirs([icon_dir, out_dir]),
    )
    .manifest_required()
    .expect("failed to embed the Sumi window icon");
}
