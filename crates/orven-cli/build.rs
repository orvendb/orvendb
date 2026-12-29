use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn output(
    program: impl AsRef<std::ffi::OsStr>,
    arguments: &[&str],
    directory: &Path,
) -> io::Result<String> {
    let result = Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other("build provenance command failed"));
    }
    String::from_utf8(result.stdout)
        .map_err(|_| io::Error::other("invalid build provenance encoding"))
}

fn main() -> io::Result<()> {
    let manifest = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR")
            .ok_or_else(|| io::Error::other("missing Cargo manifest directory"))?,
    );
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("invalid workspace layout"))?;
    let compiler = env::var_os("RUSTC").ok_or_else(|| io::Error::other("missing Rust compiler"))?;
    let version = output(compiler, &["--version"], workspace)?;
    let target = env::var("TARGET").map_err(|_| io::Error::other("missing build target"))?;
    let mut out = io::stdout().lock();
    writeln!(out, "cargo:rerun-if-env-changed=RUSTC")?;
    writeln!(
        out,
        "cargo:rustc-env=ORVENDB_BUILD_RUSTC={}",
        version.trim()
    )?;
    writeln!(out, "cargo:rustc-env=ORVENDB_BUILD_TARGET={target}")?;
    writeln!(
        out,
        "cargo:rerun-if-changed={}",
        workspace.join("crates").display()
    )?;
    if workspace.join(".git").exists() {
        let revision = output("git", &["rev-parse", "HEAD"], workspace)?;
        let revision = revision.trim();
        if !matches!(revision.len(), 40 | 64)
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(io::Error::other("invalid source revision"));
        }
        let dirty = !output(
            "git",
            &["status", "--porcelain=v1", "--untracked-files=normal"],
            workspace,
        )?
        .is_empty();
        writeln!(out, "cargo:rustc-env=ORVENDB_SOURCE_REVISION={revision}")?;
        writeln!(
            out,
            "cargo:rustc-env=ORVENDB_SOURCE_STATE={}",
            if dirty { "dirty" } else { "clean" }
        )?;
        for name in output("git", &["ls-files", "-z"], workspace)?
            .split('\0')
            .filter(|name| !name.is_empty())
        {
            writeln!(
                out,
                "cargo:rerun-if-changed={}",
                workspace.join(name).display()
            )?;
        }
        for name in ["HEAD", "index", "refs", "packed-refs"] {
            let git_path = output("git", &["rev-parse", "--git-path", name], workspace)?;
            let path = workspace.join(git_path.trim());
            if path.exists() {
                writeln!(out, "cargo:rerun-if-changed={}", path.display())?;
            }
        }
    } else {
        writeln!(out, "cargo:rustc-env=ORVENDB_SOURCE_STATE=unavailable")?;
        for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
            writeln!(
                out,
                "cargo:rerun-if-changed={}",
                workspace.join(name).display()
            )?;
        }
    }
    Ok(())
}
