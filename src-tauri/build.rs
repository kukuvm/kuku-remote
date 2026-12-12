use std::env;
use std::path::PathBuf;
use std::process::Command;

const WINDOWS_ADMIN_MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}" />
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}" />
      <supportedOS Id="{35138b9a-5d96-4fbd-8e2d-a2440225f93a}" />
      <supportedOS Id="{e2011457-1546-43c5-a5fe-008deee3d3f0}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#;

fn main() {
    emit_native_build_version();
    emit_community_build_flag();
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => compile_macos_capture(),
        Ok("ios") => compile_ios_bridge(),
        _ => {}
    }
    let attrs = tauri_build::Attributes::new().windows_attributes(
        tauri_build::WindowsAttributes::new().app_manifest(WINDOWS_ADMIN_MANIFEST),
    );
    tauri_build::try_build(attrs).expect("tauri_build failed");
}

fn emit_community_build_flag() {
    println!("cargo:rerun-if-env-changed=KUKU_COMMUNITY_BUILD");
    println!("cargo:rerun-if-env-changed=KUKU_OFFICIAL_RELEASE");
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR missing"));
    let in_private_monorepo = manifest_dir.join("../oss-overlay").is_dir();
    let explicit_community = env::var("CARGO_FEATURE_COMMUNITY_BUILD").is_ok()
        || matches!(
            env::var("KUKU_COMMUNITY_BUILD").as_deref(),
            Ok("1" | "true" | "TRUE" | "yes" | "YES")
        );
    let explicit_official = matches!(
        env::var("KUKU_OFFICIAL_RELEASE").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes" | "YES")
    );
    let is_community = if explicit_community {
        true
    } else if explicit_official {
        false
    } else {
        !in_private_monorepo
    };
    println!(
        "cargo:rustc-env=KUKU_IS_COMMUNITY_BUILD={}",
        if is_community { "1" } else { "0" }
    );
}

fn emit_native_build_version() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR missing"));
    let mut ver = None;
    for rel in ["../VERSION", "../../VERSION", "../../../VERSION"] {
        let cand = manifest_dir.join(rel);
        if cand.is_file() {
            println!("cargo:rerun-if-changed={}", cand.display());
            if let Ok(raw) = std::fs::read_to_string(&cand) {
                let clean = raw.trim().to_owned();
                if !clean.is_empty() {
                    ver = Some(clean);
                    break;
                }
            }
        }
    }
    let final_ver = ver.unwrap_or_else(|| {
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.8.0000".to_owned())
    });
    println!("cargo:rustc-env=KUKU_NATIVE_BUILD_VERSION={final_ver}");
}

fn compile_macos_capture() {
    println!("cargo:rerun-if-changed=src/macos_capture.m");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let obj = out_dir.join("macos_capture.o");
    let lib = out_dir.join("libkuku_macos_capture.a");

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x86_64",
        _ => "arm64",
    };

    let status = Command::new("clang")
        .args([
            "-fobjc-arc",
            "-fmodules",
            "-O2",
            "-arch",
            arch,
            "-mmacosx-version-min=12.3",
            "-c",
            "src/macos_capture.m",
            "-o",
        ])
        .arg(&obj)
        .status()
        .expect("failed to invoke clang for macos_capture.m");
    assert!(status.success(), "clang failed compiling src/macos_capture.m");

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libkuku_macos_capture.a");
    assert!(ar_status.success(), "ar failed creating libkuku_macos_capture.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kuku_macos_capture");
    // `@available(macOS 13.0, *)` with `-mmacosx-version-min=12.3` emits calls to
    // `___isPlatformVersionAtLeast` from Clang's `libclang_rt.osx.a`, which `rustc`
    // omits under `-nodefaultlibs` unless explicitly linked.
    if let Ok(res_out) = Command::new("clang").arg("--print-resource-dir").output()
        && res_out.status.success()
    {
        let darwin_rt = PathBuf::from(String::from_utf8_lossy(&res_out.stdout).trim())
            .join("lib")
            .join("darwin");
        if darwin_rt.join("libclang_rt.osx.a").is_file() {
            println!("cargo:rustc-link-search=native={}", darwin_rt.display());
            println!("cargo:rustc-link-lib=static=clang_rt.osx");
        }
    }
    println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
    println!("cargo:rustc-link-lib=framework=VideoToolbox");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rustc-link-lib=framework=CoreVideo");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
    println!("cargo:rustc-link-lib=framework=ApplicationServices");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
}

fn compile_ios_bridge() {
    println!("cargo:rerun-if-changed=src/ios_bridge.m");
    println!("cargo:rerun-if-env-changed=IPHONEOS_DEPLOYMENT_TARGET");
    let min_ios = env::var("IPHONEOS_DEPLOYMENT_TARGET")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "14.0".to_owned());
    let min_ios_flag = format!("-miphoneos-version-min={min_ios}");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let obj = out_dir.join("ios_bridge.o");
    let lib = out_dir.join("libkuku_ios_bridge.a");

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphoneos", "--show-sdk-path"])
        .output()
        .expect("failed to locate iphoneos SDK via xcrun");
    let sdk_path = String::from_utf8_lossy(&sdk_out.stdout).trim().to_owned();

    let status = Command::new("xcrun")
        .args([
            "--sdk",
            "iphoneos",
            "clang",
            "-fobjc-arc",
            "-O2",
            "-arch",
            "arm64",
            &min_ios_flag,
            "-isysroot",
            &sdk_path,
            "-c",
            "src/ios_bridge.m",
            "-o",
        ])
        .arg(&obj)
        .status()
        .expect("failed to invoke clang for ios_bridge.m");
    assert!(status.success(), "clang failed compiling src/ios_bridge.m");

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libkuku_ios_bridge.a");
    assert!(ar_status.success(), "ar failed creating libkuku_ios_bridge.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kuku_ios_bridge");
    println!("cargo:rustc-link-lib=framework=ReplayKit");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,AVKit");
    println!("cargo:rustc-link-lib=framework=LocalAuthentication");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=UIKit");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rustc-link-lib=framework=CoreVideo");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
