//! The two guards that confine a worker holding the loop's key to opening,
//! revising and reviewing patches: a `rad` shim first on its `PATH` that
//! refuses issue and identity writes, and a pre-push hook in every clone the
//! works makes that refuses any push but a patch's.

use crate::error::{Context, Error, Result};
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The hooks path the works' own pushes pass as `-c core.hooksPath=…`, so the
/// worker's hook does not refuse the merge.
pub const UNGUARDED_HOOKS: &str = "/var/empty";

/// The shim; `"__REAL_RAD__"` is replaced by the real `rad`, quoted.
const SHIM: &str = r#"#!/bin/sh
# dispatch's rad shim: issue and identity writes are the works' own acts.
for a in "$@"; do
  case "$a" in
    -*) continue ;;
    issue|id)
      echo "dispatch: 'rad $a' is refused in a worker. The works makes issue and identity writes from your filed result; report what you needed in your result instead." >&2
      exit 125 ;;
    *) break ;;
  esac
done
exec "__REAL_RAD__" "$@"
"#;

const REAL_RAD: &str = r#""__REAL_RAD__""#;

const PRE_PUSH: &str = r#"#!/bin/sh
# dispatch's pre-push hook: a worker opens and revises patches; merging is the works' act.
status=0
while read -r local_ref local_sha remote_ref remote_sha; do
  case "$remote_ref" in
    refs/patches|refs/heads/patches/*) ;;
    *)
      echo "dispatch: pushing to $remote_ref is refused in a worker; only refs/patches and refs/heads/patches/* may be pushed. Report this refusal in your result." >&2
      status=1 ;;
  esac
done
exit $status
"#;

/// Where the installed guards are: the directory holding the shim and the
/// hooks directory clones point `core.hooksPath` at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guards {
    pub bin: PathBuf,
    pub hooks: PathBuf,
}

/// Writes `<work>/guards/bin/rad`, which passes what it allows to
/// `real_rad`, and `<work>/guards/hooks/pre-push`, both mode 755, replacing
/// what an earlier run left.
///
/// # Errors
///
/// Fails when `real_rad` is not an absolute UTF-8 path (a relative one would
/// let the shim find itself), or when a file cannot be written.
pub fn install(work: &Path, real_rad: &Path) -> Result<Guards> {
    let real = real_rad
        .to_str()
        .filter(|_| real_rad.is_absolute())
        .ok_or_else(|| {
            Error::new(format!(
                "the real rad {} must be an absolute UTF-8 path",
                real_rad.display()
            ))
        })?;
    let root = work.join("guards");
    let guards = Guards {
        bin: root.join("bin"),
        hooks: root.join("hooks"),
    };
    let shim = SHIM.replace(REAL_RAD, &shell_quoted(real));
    write_executable(&guards.bin, "rad", shim.as_bytes())?;
    write_executable(&guards.hooks, "pre-push", PRE_PUSH.as_bytes())?;
    Ok(guards)
}

impl Guards {
    /// A worker's `PATH`: the shim's directory, then `inherited`.
    #[must_use]
    pub fn path_env(&self, inherited: Option<&OsStr>) -> OsString {
        let mut path = self.bin.clone().into_os_string();
        if let Some(inherited) = inherited.filter(|inherited| !inherited.is_empty()) {
            path.push(":");
            path.push(inherited);
        }
        path
    }

    /// Points `clone`'s hooks at the guards' hooks.
    ///
    /// # Errors
    ///
    /// Returns Git's failure.
    pub fn arm(&self, clone: &Path) -> Result<()> {
        let output = Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["config", "core.hooksPath"])
            .arg(&self.hooks)
            .output()
            .context(|| format!("cannot run git to arm {}", clone.display()))?;
        if !output.status.success() {
            return Err(Error::new(format!(
                "cannot arm {}: {}",
                clone.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }
}

/// `word` as one single-quoted shell word.
fn shell_quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// Writes `dir/name` with mode 755 by staging it beside the target and
/// renaming it into place, so a program running the old file keeps it.
fn write_executable(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(dir).context(|| format!("cannot create {}", dir.display()))?;
    let target = dir.join(name);
    let staged = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(&staged)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staged, &target));
    if let Err(error) = written {
        let _ = fs::remove_file(&staged);
        return Err(Error::new(format!(
            "cannot write {}: {error}",
            target.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_in_the_real_rad_is_kept_inside_one_shell_word() {
        assert_eq!(shell_quoted("/opt/it's/rad"), r"'/opt/it'\''s/rad'");
    }

    #[test]
    fn the_shim_replaces_only_the_real_rad_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let guards = install(dir.path(), Path::new("/opt/rad/bin/rad")).unwrap();
        let shim = fs::read_to_string(guards.bin.join("rad")).unwrap();
        assert_eq!(shim, SHIM.replace(REAL_RAD, "'/opt/rad/bin/rad'"), "{shim}");
        assert_eq!(
            fs::read_to_string(guards.hooks.join("pre-push")).unwrap(),
            PRE_PUSH
        );
    }

    #[test]
    fn a_relative_real_rad_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let error = install(dir.path(), Path::new("rad"))
            .unwrap_err()
            .to_string();
        assert_eq!(error, "the real rad rad must be an absolute UTF-8 path");
    }

    #[test]
    fn the_shim_directory_comes_first_on_the_path() {
        let guards = Guards {
            bin: PathBuf::from("/w/guards/bin"),
            hooks: PathBuf::from("/w/guards/hooks"),
        };
        assert_eq!(
            guards.path_env(Some(OsStr::new("/usr/bin:/bin"))),
            "/w/guards/bin:/usr/bin:/bin"
        );
        assert_eq!(guards.path_env(None), "/w/guards/bin");
        assert_eq!(guards.path_env(Some(OsStr::new(""))), "/w/guards/bin");
    }
}
