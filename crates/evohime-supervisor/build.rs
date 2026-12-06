use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../desktop/evohime-electron/resources/evohime-agent.ico");
    println!("cargo:rerun-if-env-changed=EVOHIME_SKIP_WINDOWS_RESOURCE_EMBEDDING");

    if env::var("EVOHIME_SKIP_WINDOWS_RESOURCE_EMBEDDING").as_deref() == Ok("1") {
        return Ok(());
    }

    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }

    if env::var("CARGO_CFG_TARGET_ENV")? != "msvc" {
        println!("cargo:warning=EvoHime executable icon embedding currently requires the MSVC Windows target");
        return Ok(());
    }

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").ok_or("Cargo did not set CARGO_MANIFEST_DIR")?,
    );
    let icon_path = manifest_dir.join("../../desktop/evohime-electron/resources/evohime-agent.ico");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?);
    let resource_script = out_dir.join("evohime-icon.rc");
    let resource_file = out_dir.join("evohime-icon.res");
    let icon_path = icon_path.canonicalize()?;
    let icon_path = icon_path.to_string_lossy();
    let icon_path = icon_path
        .strip_prefix("\\\\?\\")
        .unwrap_or(icon_path.as_ref());
    let escaped_icon_path = icon_path.replace('\\', "\\\\");
    let resource_source = format!("IDI_ICON1 ICON \"{escaped_icon_path}\"\n");
    fs::write(&resource_script, resource_source)?;

    let status = Command::new("rc.exe")
        .arg("/nologo")
        .arg(format!("/fo{}", resource_file.display()))
        .arg(&resource_script)
        .status()?;
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "rc.exe failed to compile the EvoHime icon",
        )
        .into());
    }

    println!("cargo:rustc-link-arg-bins={}", resource_file.display());
    Ok(())
}
