use std::{env, path::PathBuf};

// Check that the producer staged an embedded bundle for the selected target.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target =
        env::var("TARGET").map_err(|error| format!("Failed to read resource target: {error}"))?;
    let package = env::var("CARGO_PKG_NAME")
        .map_err(|error| format!("Failed to read resource package: {error}"))?;
    let directory = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").ok_or("Failed to locate resource package")?,
    );
    println!("cargo:rerun-if-changed=native");
    if package.strip_prefix("p4rust-resources-") == Some(target.as_str())
        && !directory.join("native/bundle.rs").is_file()
    {
        return Err(
            "Failed to find embedded native bundle; run cargo xtask build in a source checkout"
                .into(),
        );
    }
    Ok(())
}
