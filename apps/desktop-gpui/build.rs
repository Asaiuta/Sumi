use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/windows/sumi.rc");
    println!("cargo:rerun-if-changed=assets/tray/sumi-light.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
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
