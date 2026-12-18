fn main() -> Result<(), Box<dyn std::error::Error>> {
    let inputs = ["../../src/Mumble.proto", "../../src/MumbleUDP.proto"];
    for path in inputs {
        println!("cargo:rerun-if-changed={path}");
    }
    prost_build::Config::new()
        .protoc_executable(protoc_bin_vendored::protoc_bin_path()?)
        .compile_protos(&inputs, &["../../src"])?;
    Ok(())
}
