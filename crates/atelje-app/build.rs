fn main() {
    println!("cargo:rerun-if-changed=../../build/icon.ico");
    #[cfg(target_os = "windows")]
    {
        winresource::WindowsResource::new()
            .set_icon("../../build/icon.ico")
            .set("ProductName", "Atelje")
            .set("FileDescription", "Atelje")
            .set("InternalName", "atelje")
            .set("OriginalFilename", "atelje.exe")
            .set("CompanyName", "Chipi Chapa Corp")
            .compile()
            .expect("compile Atelje Windows icon and version resources");
    }
}
