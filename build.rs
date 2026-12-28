fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Nếu máy chưa đặt biến PROTOC, dùng bản protoc đóng gói sẵn trong crate
    if std::env::var_os("PROTOC").is_none() {
        let protoc_path = protoc_bin_vendored::protoc_bin_path()?;
        // Rust edition 2024 yêu cầu unsafe cho set_var; #[allow] tránh cảnh báo nếu bạn đang dùng edition 2021
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var("PROTOC", protoc_path);
        }
    }

    println!("cargo:rerun-if-changed=proto/shop.proto");
    tonic_build::compile_protos("proto/shop.proto")?;
    Ok(())
}
