use std::{
    fs, io,
    path::{Path, PathBuf},
};

use build_support::{
    binaries_config,
    cargo::{self, Target},
    features, platform, skia, skia_bindgen,
};

mod build_support;

const SKIA_HEADERS_TAG: &str = "m158.4";
const SKIA_HEADERS_URL: &str = "https://codeload.github.com/rust-skia/skia/tar.gz/m158.4";

fn main() -> Result<(), io::Error> {
    if env::is_docs_rs_build() {
        println!("DETECTED DOCS_RS BUILD");
        return fake_bindings();
    }

    let skia_debug = env::is_skia_debug();
    let cargo_target = cargo::target();

    let features = {
        let mut features = features::Features::from_cargo_env();
        if features.backend_without_engine() {
            return Err(io::Error::other(
                "the `vulkan` and `metal` features require at least one rendering engine: `ganesh` or `graphite`",
            ));
        }
        let missing_dependencies = features.missing_dependencies();
        if !missing_dependencies.is_empty() {
            return Err(io::Error::other(format!(
                "Missing dependent features: {missing_dependencies}"
            )));
        }

        let redundant_features = platform::redundant_features(&features, &cargo_target);
        if !redundant_features.is_empty() {
            #[cfg(feature = "binary-cache")]
            if build_support::binary_cache::should_export().is_some() {
                return Err(io::Error::other(format!(
                    "Can't produce binaries with redundant features: {redundant_features}"
                )));
            }
            cargo::warning(format!(
                "Redundant features: {redundant_features}. Disabled for the build and binary download."
            ));
            features -= redundant_features;
            cargo::warning(format!("Final features: {features}"));
        }

        features
    };

    let binaries_config =
        binaries_config::BinariesConfiguration::from_features(&features, skia_debug);

    let mut skia_headers_dir: Option<PathBuf> = None;
    let mut sysroot: Option<String> = None;

    if let Some(source_dir) = env::source_dir() {
        skia_headers_dir = Some(source_dir.clone());
        if let Some(search_path) = env::skia_lib_search_path() {
            println!("STARTING BIND AGAINST SYSTEM SKIA");

            binaries_config.import(&search_path, false).unwrap();

            let definitions = skia_bindgen::definitions::from_env();
            generate_bindings(
                &features,
                definitions,
                &binaries_config,
                &source_dir,
                cargo_target.clone(),
                None,
            );
        } else {
            if cfg!(feature = "no-compile") {
                panic!("Refusing to offline-build skia with no-compile feature");
            }

            println!("STARTING OFFLINE BUILD");

            let final_build_configuration = build_from_source(
                features.clone(),
                &binaries_config,
                &source_dir,
                skia_debug,
                true,
            );
            sysroot = final_build_configuration.sysroot.clone();
            let definitions = skia_bindgen::definitions::from_ninja_features(
                &features,
                final_build_configuration.use_system_libraries,
                &binaries_config.output_directory,
            );
            generate_bindings(
                &features,
                definitions,
                &binaries_config,
                &source_dir,
                final_build_configuration.target,
                sysroot.as_deref(),
            );
        }
    } else {
        #[allow(unused_variables)]
        let build_skia = true;

        #[cfg(feature = "binary-cache")]
        let build_skia = build_support::binary_cache::try_prepare_download(&binaries_config);

        if build_skia {
            if cfg!(feature = "no-compile") {
                panic!("Refusing to full-build skia with no-compile feature");
            }

            println!("STARTING A FULL BUILD");
            println!("HOST: {}", cargo::host());

            let source_dir = std::env::current_dir().unwrap().join("skia");
            skia_headers_dir = Some(source_dir.clone());
            let final_build_configuration = build_from_source(
                features.clone(),
                &binaries_config,
                &source_dir,
                skia_debug,
                false,
            );
            sysroot = final_build_configuration.sysroot.clone();
            let definitions = skia_bindgen::definitions::from_ninja_features(
                &features,
                final_build_configuration.use_system_libraries,
                &binaries_config.output_directory,
            );
            generate_bindings(
                &features,
                definitions,
                &binaries_config,
                &source_dir,
                final_build_configuration.target,
                sysroot.as_deref(),
            );
        }
    };

    if cargo::target().system == "linux" {
        build_support::private_symbols::rename(&binaries_config.output_directory)?;
    }

    // why: libnsh-persistent-cache.a references SkData in libskia.a, so it must be emitted before commit_to_cargo for GNU ld.
    if features.ganesh() {
        let headers_dir = match skia_headers_dir {
            Some(dir) => dir,
            None => ensure_skia_headers(&cargo::output_directory())?,
        };
        compile_persistent_cache(&headers_dir, &cargo_target, sysroot.as_deref(), skia_debug)?;
    }

    binaries_config.commit_to_cargo();

    #[cfg(feature = "binary-cache")]
    if let Some(staging_directory) = build_support::binary_cache::should_export() {
        build_support::binary_cache::publish(&binaries_config, &staging_directory);
    }

    Ok(())
}

#[cfg(feature = "binary-cache")]
fn ensure_skia_headers(out_dir: &Path) -> io::Result<PathBuf> {
    use std::{
        ffi::OsStr,
        io::Cursor,
        path::Component,
        process::Command,
    };

    let dest = out_dir.join(format!("skia-headers-{SKIA_HEADERS_TAG}"));
    let stamp = dest.join(".complete");
    let marker = dest.join("include/gpu/ganesh/GrContextOptions.h");
    if stamp.is_file() && marker.is_file() {
        return Ok(dest);
    }

    let tmp = out_dir.join(format!("skia-headers-{SKIA_HEADERS_TAG}.tmp"));
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::create_dir_all(&tmp)?;

    // why: codeload.github.com does not support resuming archive downloads.
    let output = Command::new("curl")
        .args(["-L", "-f", "-sS", SKIA_HEADERS_URL])
        .output()
        .map_err(|err| io::Error::other(format!("curl failed to start: {err}")))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp);
        return Err(io::Error::other(format!(
            "failed to download {SKIA_HEADERS_URL}: {} ({})",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }

    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(output.stdout)));
    let unpack_result: io::Result<()> = (|| {
        for entry in archive.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?.into_owned();
            let mut components = path.components();
            if components.next().is_none() {
                continue;
            }
            let relative = components.as_path();
            if !matches!(
                relative.components().next(),
                Some(Component::Normal(name)) if name == OsStr::new("include")
            ) {
                continue;
            }
            if !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            {
                return Err(io::Error::other(format!(
                    "archive entry leaves unpack directory: {}",
                    path.display()
                )));
            }
            let target = tmp.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.unpack(&target)?;
        }
        Ok(())
    })();

    if let Err(err) = unpack_result {
        let _ = fs::remove_dir_all(&tmp);
        return Err(err);
    }
    if !tmp.join("include/gpu/ganesh/GrContextOptions.h").is_file() {
        let _ = fs::remove_dir_all(&tmp);
        return Err(io::Error::other(
            "downloaded Skia headers archive is missing include/gpu/ganesh/GrContextOptions.h",
        ));
    }

    // why: writing .complete last prevents a failed unpack from vouching for partial headers.
    fs::write(tmp.join(".complete"), SKIA_HEADERS_TAG)?;
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}

#[cfg(not(feature = "binary-cache"))]
fn ensure_skia_headers(_out_dir: &Path) -> io::Result<PathBuf> {
    Err(io::Error::other(
        "binary-cache feature is required to download Skia headers for prebuilt binaries",
    ))
}

fn compile_persistent_cache(
    headers_dir: &Path,
    target: &Target,
    sysroot: Option<&str>,
    skia_debug: bool,
) -> io::Result<()> {
    cargo::rerun_if_file_changed("src/persistent_cache.h");
    cargo::rerun_if_file_changed("src/persistent_cache.cpp");

    let mut cc_build = cc::Build::new();
    // why: compiling into OUT_DIR keeps private_symbols::rename from touching our archive.
    cc_build
        .cpp(true)
        .file("src/persistent_cache.cpp")
        .include("src")
        .include(headers_dir)
        .out_dir(cargo::output_directory());

    if !skia_debug {
        cc_build.define("NDEBUG", None);
    }

    // why: non-MSVC libskia.a builds with -fno-rtti; MSVC keeps /GR because std::function needs typeid.
    if target.builds_with_msvc() {
        cc_build.flag("/std:c++20").flag("/GR");
    } else {
        cc_build.flag("-std=c++20").flag("-fno-rtti");
    }

    if target.system == "android" {
        // why: cc links libc++_shared by default, which no APK carries; Skia's libraries already link c++_static.
        cc_build.cpp_link_stdlib(None);
        let ndk = cargo::env_var("ANDROID_NDK");
        if ndk.is_none() {
            configure_android_without_ndk(&mut cc_build, target);
        } else {
            let args = platform::bindgen_and_cc_args(target, sysroot);
            if let Some(target_override) = &args.target_override {
                for arg in args.shared_args {
                    if !arg.starts_with("--target=") {
                        cc_build.flag(&arg);
                    }
                }
                cc_build.flag(format!("--target={target_override}"));
            } else {
                for arg in args.shared_args {
                    cc_build.flag(&arg);
                }
            }
        }
        resolve_android_cxx(&mut cc_build, target, ndk.as_deref());
    } else {
        let args = platform::bindgen_and_cc_args(target, sysroot);
        for arg in args.shared_args {
            cc_build.flag(&arg);
        }
        if let Some(target_override) = &args.target_override {
            cc_build.flag(format!("--target={target_override}"));
        }
    }

    cc_build
        .try_compile("nsh-persistent-cache")
        .map_err(io::Error::other)
}

fn configure_android_without_ndk(cc_build: &mut cc::Build, target: &Target) {
    let target_str = target.to_string();
    let clang_target = if target_str.ends_with(|c: char| c.is_ascii_digit()) {
        target_str
    } else {
        format!("{target_str}26")
    };
    cc_build.flag(format!("--target={clang_target}"));
    cc_build.flag("-D__ANDROID_API__=26");
}

fn resolve_android_cxx(cc_build: &mut cc::Build, target: &Target, ndk: Option<&str>) {
    let triple_env = target.to_string().replace('-', "_");
    let cxx_env = format!("CXX_{triple_env}");
    if cargo::env_var(&cxx_env).is_some() || cargo::env_var("CXX").is_some() {
        return;
    }
    let cc_env = format!("CC_{triple_env}");
    if let Some(cc_path) = cargo::env_var(&cc_env).or_else(|| cargo::env_var("CC")) {
        if cc_path.ends_with("clang") {
            let cxx_path = format!("{cc_path}++");
            if Path::new(&cxx_path).is_file() {
                cc_build.compiler(cxx_path);
                return;
            }
        }
    }
    let ndk_owned = ndk.map(str::to_owned).or_else(|| {
        cargo::env_var("ANDROID_NDK_HOME").or_else(|| cargo::env_var("ANDROID_NDK_LATEST_HOME"))
    });
    if let Some(ndk_dir) = ndk_owned {
        let host_tag = if cfg!(target_os = "windows") {
            "windows-x86_64"
        } else if cfg!(target_os = "linux") {
            "linux-x86_64"
        } else if cfg!(target_os = "macos") {
            "darwin-x86_64"
        } else {
            return;
        };
        let bin = Path::new(&ndk_dir)
            .join("toolchains")
            .join("llvm")
            .join("prebuilt")
            .join(host_tag)
            .join("bin");
        let target_str = target.to_string();
        let versioned = if target_str.ends_with(|c: char| c.is_ascii_digit()) {
            format!("{target_str}-clang++")
        } else {
            format!("{target_str}26-clang++")
        };
        let exe = if cfg!(target_os = "windows") { ".exe" } else { "" };
        for name in [format!("{versioned}{exe}"), format!("clang++{exe}")] {
            let path = bin.join(name);
            if path.is_file() {
                cc_build.compiler(path);
                return;
            }
        }
    }
}

fn build_from_source(
    features: features::Features,
    binaries_config: &binaries_config::BinariesConfiguration,
    skia_source_dir: &std::path::Path,
    skia_debug: bool,
    offline: bool,
) -> skia::FinalBuildConfiguration {
    let build_config = skia::BuildConfiguration::from_features(features, skia_debug);
    let final_configuration = skia::FinalBuildConfiguration::from_build_configuration(
        &build_config,
        skia::env::use_system_libraries(),
        skia_source_dir,
    );

    skia::build(
        &final_configuration,
        binaries_config,
        skia::env::ninja_command(),
        skia::env::gn_command(),
        offline,
    );
    if final_configuration.target.is_emscripten() {
        binaries_config.copy_emscripten_ninja_archives_for_linking();
    }

    final_configuration
}

fn generate_bindings(
    features: &features::Features,
    definitions: Vec<skia_bindgen::Definition>,
    binaries_config: &binaries_config::BinariesConfiguration,
    skia_source_dir: &std::path::Path,
    target: Target,
    sysroot: Option<&str>,
) {
    skia_bindgen::definitions::save_definitions(&definitions, &binaries_config.output_directory)
        .expect("failed to write Skia defines");

    let bindings_config = skia_bindgen::Configuration::new(features, definitions, skia_source_dir);
    skia_bindgen::generate_bindings(
        &bindings_config,
        &binaries_config.output_directory,
        target,
        sysroot,
    );
}

fn fake_bindings() -> Result<(), io::Error> {
    let source = std::path::Path::new("bindings_docs.rs");
    if !source.exists() {
        return Err(io::Error::other(
            "bindings_docs.rs is missing from the published skia-bindings \
             tarball. Publish skia-bindings with `just publish-bindings-docs`, \
             which puts the documentation bindings in the tarball. Without this \
             file, docs.rs builds of skia-safe and every downstream crate fail \
             here. See \
             https://github.com/rust-skia/rust-skia/issues/720",
        ));
    }
    println!("COPYING bindings_docs.rs to OUT_DIR/skia/bindings.rs");
    let bindings_parent = cargo::output_directory().join(binaries_config::SKIA_OUTPUT_DIR);
    fs::create_dir_all(&bindings_parent)?;
    fs::copy(source, bindings_parent.join("bindings.rs")).map(|_| ())
}

mod env {
    use crate::build_support::cargo;
    use std::path::PathBuf;

    pub fn source_dir() -> Option<PathBuf> {
        cargo::env_var("SKIA_SOURCE_DIR").map(PathBuf::from)
    }

    pub fn skia_lib_search_path() -> Option<PathBuf> {
        cargo::env_var("SKIA_LIBRARY_SEARCH_PATH").map(PathBuf::from)
    }

    pub fn is_skia_debug() -> bool {
        matches!(cargo::env_var("SKIA_DEBUG"), Some(v) if v != "0")
    }

    pub fn is_docs_rs_build() -> bool {
        matches!(cargo::env_var("DOCS_RS"), Some(v) if v != "0")
    }
}
