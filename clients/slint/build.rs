fn main() {
    let build = include_str!("build-number.txt")
        .trim()
        .parse::<u32>()
        .unwrap();
    assert!(build > 0);
    println!("cargo:rustc-env=RBLE_DESKTOP_BUILD={build}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=rble.ico");
        println!("cargo:rerun-if-changed=rble.manifest");
        println!("cargo:rerun-if-changed=rble.rc");
        embed_resource::compile("rble.rc", [format!("RBLE_BUILD={build}")])
            .manifest_required()
            .expect("Windows application icon and manifest");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/movie/apple.m");
        println!("cargo:rerun-if-changed=src/mentions.m");
        println!("cargo:rerun-if-changed=src/window.m");
        cc::Build::new()
            .file("src/movie/apple.m")
            .file("src/mentions.m")
            .file("src/window.m")
            .define(
                "RBLE_PREVIEW",
                if std::env::var_os("CARGO_FEATURE_PREVIEW").is_some() {
                    "1"
                } else {
                    "0"
                },
            )
            .flag("-fobjc-arc")
            .compile("rble_player");
        for kit in [
            "AppKit",
            "AVKit",
            "WebKit",
            "QuartzCore",
            "AVFoundation",
            "CoreMedia",
            "UserNotifications",
        ] {
            println!("cargo:rustc-link-lib=framework={kit}");
        }
    }
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/rble.slint", config).expect("Rble UI");
}
