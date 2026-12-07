use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/windows/sumi.rc");
    println!("cargo:rerun-if-changed=assets/tray/sumi-light.ico");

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

    embed_resource::compile(
        resource_dir.join("sumi.rc"),
        embed_resource::ParamsIncludeDirs([icon_dir]),
    )
    .manifest_required()
    .expect("failed to embed the Sumi window icon");
}
