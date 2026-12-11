use std::env;

fn main() {
    println!("cargo:rerun-if-changed=Info.plist");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let directory = env::var("CARGO_MANIFEST_DIR").unwrap();
        println!(
            "cargo:rustc-link-arg-bin=ifocus=-Wl,-sectcreate,__TEXT,__info_plist,{directory}/Info.plist"
        );
    }
}
