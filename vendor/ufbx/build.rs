fn main() {
    println!("cargo:rerun-if-changed=ufbx.c");
    println!("cargo:rerun-if-changed=ufbx.h");
    cc::Build::new().file("ufbx.c").compile("ufbx");
}
