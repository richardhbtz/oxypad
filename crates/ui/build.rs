fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    winresource::WindowsResource::new()
        .set_icon_with_id("../../assets/icon.ico", "1")
        .set("ProductName", "Oxypad")
        .set("FileDescription", "Oxypad")
        .compile()
        .expect("cannot embed the icon");
}
