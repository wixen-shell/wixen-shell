//! Embeds the Windows resources (the application icon) into wixen-shell.exe.

fn main() {
    println!("cargo:rerun-if-changed=wixen-shell.rc");
    println!("cargo:rerun-if-changed=../../assets/wixen.ico");
    embed_resource::compile("wixen-shell.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
