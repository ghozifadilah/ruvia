fn main() {
    println!("cargo:rerun-if-changed=assets/ruvia.ico");

    #[cfg(windows)]
    {
        if std::path::Path::new("assets/ruvia.ico").exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/ruvia.ico");
            res.set("ProductName", "Ruvia");
            res.set("FileDescription", "Ruvia — API Development Workspace");
            res.set("OriginalFilename", "ruvia.exe");
            res.set("InternalName", "ruvia");
            if let Err(err) = res.compile() {
                panic!("Failed to compile Windows icon resource: {err}");
            }
        }
    }
}
