//! Puts Lys inside of its installer. `LYS_EXE` is the path of the browser, already built.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=../assets");
    println!("cargo:rerun-if-env-changed=LYS_EXE");
    // Without it, the installer builds but has nothing to install.
    let browser = env::var("LYS_EXE").map_or(vec![], |file| {
        println!("cargo:rerun-if-changed={file}");
        fs::read(&file).unwrap_or_else(|e| panic!("LYS_EXE: {file}: {e}"))
    });
    let mut packed = (browser.len() as u64).to_le_bytes().to_vec();
    packed.extend(miniz_oxide::deflate::compress_to_vec_zlib(&browser, 9));
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("browser"), packed).unwrap();

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("../assets/lys.ico", "1").set_icon_with_id("../assets/lys-dark.ico", "2");
    resource.set("ProductName", "Lys").set("FileDescription", "Lys Setup");
    // Windows would ask for an administrator because of the name of the file.
    resource.set_manifest(
        r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>"#,
    );
    resource.compile().expect("failed to embed the Windows resources");
}
