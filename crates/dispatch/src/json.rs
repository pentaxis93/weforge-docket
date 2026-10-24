//! dispatch's one stored JSON form and the atomic writes that keep it.

use crate::error::{Context, Error, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Pretty-printed with two-space indentation and a trailing newline. Struct
/// fields keep their declaration order and typed maps are `BTreeMap`s with
/// sorted keys. A `serde_json::Value` keeps the order its keys were inserted in.
///
/// # Panics
///
/// Panics if `value` cannot serialize to JSON, which dispatch's stored types
/// always can.
pub fn to_bytes<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"  ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, formatter);
    value
        .serialize(&mut serializer)
        .expect("dispatch's stored types serialize to JSON");
    bytes.push(b'\n');
    bytes
}

/// Parses JSON, naming `what` in the problem it reports.
///
/// # Errors
///
/// Returns the parse failure, prefixed with `what`.
pub fn parse<T: DeserializeOwned>(bytes: &[u8], what: &str) -> std::result::Result<T, String> {
    serde_json::from_slice(bytes).map_err(|error| format!("{what} is not valid: {error}"))
}

/// Writes `value` to `path` in the stored form: staged beside the target,
/// synced, renamed into place, then the directory synced.
///
/// # Errors
///
/// Returns the I/O failure, naming `path`.
pub fn write_atomic(path: &Path, value: &impl Serialize) -> Result<()> {
    write_bytes_atomic(path, &to_bytes(value))
}

/// Writes `text` to `path` the way [`write_atomic`] writes JSON.
///
/// # Errors
///
/// Returns the I/O failure, naming `path`.
pub fn write_text_atomic(path: &Path, text: &str) -> Result<()> {
    write_bytes_atomic(path, text.as_bytes())
}

/// Reads and parses the stored JSON at `path`.
///
/// # Errors
///
/// Returns the read or parse failure, naming `path`.
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).context(|| format!("cannot read {}", path.display()))?;
    parse(&bytes, &path.display().to_string()).map_err(Error::new)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(format!("{} names no file", path.display())))?;
    let staged = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staged, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&staged);
        return Err(Error::new(format!(
            "cannot write {}: {error}",
            path.display()
        )));
    }
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .context(|| format!("cannot sync {}", parent.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Sample {
        zebra: u8,
        apple: BTreeMap<String, String>,
    }

    fn sample() -> Sample {
        let apple = BTreeMap::from([
            ("b".to_string(), "é".to_string()),
            ("a".to_string(), "x".to_string()),
        ]);
        Sample { zebra: 1, apple }
    }

    #[test]
    fn stored_json_is_pretty_ordered_and_ends_with_a_newline() {
        let text = String::from_utf8(to_bytes(&sample())).unwrap();
        assert_eq!(
            text,
            "{\n  \"zebra\": 1,\n  \"apple\": {\n    \"a\": \"x\",\n    \"b\": \"é\"\n  }\n}\n"
        );
    }

    #[test]
    fn parse_names_what_did_not_parse() {
        let problem = parse::<BTreeMap<String, u8>>(b"[", "decision.json").unwrap_err();
        assert!(
            problem.starts_with("decision.json is not valid"),
            "{problem}"
        );
    }

    #[test]
    fn a_written_value_reads_back_and_leaves_no_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.json");
        write_atomic(&path, &sample()).unwrap();
        assert_eq!(read::<Sample>(&path).unwrap(), sample());
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["sample.json"]);
    }

    #[test]
    fn writing_again_replaces_the_earlier_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        write_text_atomic(&path, "first\n").unwrap();
        write_text_atomic(&path, "second\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");
    }

    #[test]
    fn a_write_into_a_missing_directory_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent").join("note.md");
        let error = write_text_atomic(&path, "text").unwrap_err().to_string();
        assert!(error.starts_with("cannot write "), "{error}");
        assert!(error.contains("note.md"), "{error}");
    }

    #[test]
    fn reading_a_malformed_file_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.json");
        fs::write(&path, "[").unwrap();
        let error = read::<Sample>(&path).unwrap_err().to_string();
        assert!(error.contains("bad.json is not valid"), "{error}");
    }
}
