fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let source = "src/ui/transcript/playback/player.m";
        println!("cargo:rerun-if-changed={source}");
        // Clang otherwise defaults to the installed SDK, which can be newer than
        // the deployment target of the Rust executable that loads this object.
        let target = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
            .args(["--print", "deployment-target", "--target"])
            .arg(std::env::var_os("TARGET").unwrap())
            .output()
            .expect("read the Rust macOS deployment target");
        assert!(
            target.status.success(),
            "could not read the Rust deployment target"
        );
        let deployment = std::str::from_utf8(&target.stdout)
            .unwrap()
            .trim()
            .strip_prefix("MACOSX_DEPLOYMENT_TARGET=")
            .unwrap();
        println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
        cc::Build::new()
            .file(source)
            .flag(format!("-mmacosx-version-min={deployment}"))
            .flag("-fobjc-arc")
            .compile("fastvibe_media");
        for framework in [
            "AVFoundation",
            "Foundation",
            "CoreMedia",
            "CoreVideo",
            "VideoToolbox",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
