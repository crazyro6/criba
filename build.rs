fn main() {
    println!("cargo:rerun-if-changed=criba.ico");
    winresource::WindowsResource::new().set_icon("criba.ico").compile().expect("falta rc.exe del SDK de Windows");
}
