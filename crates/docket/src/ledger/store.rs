//! The file store over a checkout of the ledger repository. Each record is
//! one file; the store reads and writes them and commits nothing.

use super::records::{
    DATE_FORMAT, Escalation, EscalationStatus, FORMAT_VERSION, RunJournal, TriageRecord,
};
use crate::error::{Context, Error, Result};
use crate::json;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::path::{Path, PathBuf};
use time::Date;
use time::macros::format_description;

#[derive(Clone, Debug)]
pub struct Ledger {
    root: PathBuf,
}

impl Ledger {
    /// # Errors
    ///
    /// Returns an error when `root` holds no `.git`, so it is not a checkout.
    pub fn open(root: &Path) -> Result<Ledger> {
        if !root.join(".git").exists() {
            return Err(Error::new(format!(
                "{} is not a checkout of the ledger: it holds no .git",
                root.display()
            )));
        }
        Ok(Ledger {
            root: root.to_path_buf(),
        })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// # Errors
    ///
    /// Returns the read or parse failure of the record, or an invalid name.
    pub fn triage(&self, rid: &str, issue: &str) -> Result<Option<TriageRecord>> {
        read_record(&self.triage_path(rid, issue)?)
    }

    /// # Errors
    ///
    /// Returns the write failure, or an invalid name.
    pub fn write_triage(&self, record: &TriageRecord) -> Result<()> {
        write_record(&self.triage_path(&record.rid, &record.issue)?, record)
    }

    /// Every triage record of one repository, in file-name order.
    ///
    /// # Errors
    ///
    /// Returns the first read or parse failure.
    pub fn triages(&self, rid: &str) -> Result<Vec<TriageRecord>> {
        let directory = self.root.join("issues").join(rid_segment(rid)?);
        read_all(&directory, |name| has_extension(name, "json"))
    }

    /// # Errors
    ///
    /// Returns the read or parse failure of the record, or an invalid name.
    pub fn escalation(&self, id: &str) -> Result<Option<Escalation>> {
        read_record(&self.escalation_dir(id)?.join("escalation.json"))
    }

    /// Writes `escalation.json` and renders `escalation.md` from the record,
    /// so the human form never differs from the stored one.
    ///
    /// # Errors
    ///
    /// Returns the write failure, or an invalid name.
    pub fn write_escalation(&self, e: &Escalation) -> Result<()> {
        let directory = self.escalation_dir(&e.id)?;
        write_record(&directory.join("escalation.json"), e)?;
        json::write_text_atomic(&directory.join("escalation.md"), &render_escalation(e))
    }

    /// Every escalation, in id order.
    ///
    /// # Errors
    ///
    /// Returns the first read or parse failure.
    pub fn escalations(&self) -> Result<Vec<Escalation>> {
        let directory = self.root.join("escalations");
        let mut ids = Vec::new();
        for name in entry_names(&directory)? {
            if directory.join(&name).join("escalation.json").is_file() {
                ids.push(name);
            }
        }
        let mut escalations = Vec::new();
        for id in ids {
            escalations.extend(self.escalation(&id)?);
        }
        Ok(escalations)
    }

    /// The next free id for `date`: one more than the highest taken that day.
    ///
    /// # Errors
    ///
    /// Returns the failure to list the escalations.
    pub fn next_escalation_id(&self, date: Date) -> Result<String> {
        let prefix = format!("esc-{}-", compact(date));
        let highest = entry_names(&self.root.join("escalations"))?
            .iter()
            .filter_map(|name| name.strip_prefix(&prefix)?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        Ok(format!("{prefix}{}", highest + 1))
    }

    /// The operator's answer files of one escalation as (file name, text),
    /// sorted by name. Bytes that are not UTF-8 are replaced, so one garbled
    /// file reaches the answer reader as text it can reject without hiding
    /// the files beside it.
    ///
    /// # Errors
    ///
    /// Returns the failure to list or read the files.
    pub fn answer_files(&self, id: &str) -> Result<Vec<(String, String)>> {
        let directory = self.escalation_dir(id)?;
        let mut answers = Vec::new();
        for name in entry_names(&directory)? {
            if name.starts_with("answer-") && has_extension(&name, "md") {
                let path = directory.join(&name);
                let bytes =
                    fs::read(&path).context(|| format!("cannot read {}", path.display()))?;
                answers.push((name, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        Ok(answers)
    }

    /// The ids of the directories under `escalations/` that hold an answer
    /// file but no escalation, in id order: answers naming an identifier the
    /// loop never gave.
    ///
    /// # Errors
    ///
    /// Returns the failure to list or read the files.
    pub fn unknown_answer_ids(&self) -> Result<Vec<String>> {
        let directory = self.root.join("escalations");
        let mut unknown = Vec::new();
        for name in entry_names(&directory)? {
            let known = directory.join(&name).join("escalation.json").is_file();
            if directory.join(&name).is_dir() && !known && !self.answer_files(&name)?.is_empty() {
                unknown.push(name);
            }
        }
        Ok(unknown)
    }

    /// # Errors
    ///
    /// Returns the read or parse failure of the journal.
    pub fn journal(&self, date: Date) -> Result<Option<RunJournal>> {
        read_record(&self.journal_path(date))
    }

    /// # Errors
    ///
    /// Returns the write failure.
    pub fn write_journal(&self, j: &RunJournal) -> Result<()> {
        write_record(&self.journal_path(j.date), j)
    }

    /// Every run journal, oldest first.
    ///
    /// # Errors
    ///
    /// Returns the first read or parse failure.
    pub fn journals(&self) -> Result<Vec<RunJournal>> {
        read_all(&self.root.join("runs"), |name| has_extension(name, "json"))
    }

    /// The latest journal of a day before `date` that briefed on its own: a
    /// run folded into a later briefing is passed over.
    ///
    /// # Errors
    ///
    /// Returns the first read or parse failure.
    pub fn journal_before(&self, date: Date) -> Result<Option<RunJournal>> {
        Ok(self
            .journals()?
            .into_iter()
            .rfind(|journal| journal.date < date && journal.folded_into.is_none()))
    }

    /// The journals of the runs folded into the briefing of `date`, oldest
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the first read or parse failure.
    pub fn folded_into(&self, date: Date) -> Result<Vec<RunJournal>> {
        Ok(self
            .journals()?
            .into_iter()
            .filter(|journal| journal.folded_into == Some(date))
            .collect())
    }

    /// Every correction note in file-name order, each under a `## <file>`
    /// heading.
    ///
    /// # Errors
    ///
    /// Returns the failure to list or read the notes.
    pub fn corrections_text(&self) -> Result<String> {
        let directory = self.root.join("corrections");
        let mut sections = Vec::new();
        for name in entry_names(&directory)? {
            if !has_extension(&name, "md") {
                continue;
            }
            let path = directory.join(&name);
            let note =
                fs::read_to_string(&path).context(|| format!("cannot read {}", path.display()))?;
            sections.push(format!("## {name}\n\n{}\n", note.trim_end()));
        }
        Ok(sections.join("\n"))
    }

    /// # Errors
    ///
    /// Returns the failure to list the notes.
    pub fn corrections_count(&self) -> Result<u32> {
        let notes = entry_names(&self.root.join("corrections"))?
            .iter()
            .filter(|name| has_extension(name, "md"))
            .count();
        u32::try_from(notes).map_err(|_| Error::new("corrections hold too many notes to count"))
    }

    /// # Errors
    ///
    /// Returns the write failure.
    pub fn write_briefing(&self, date: Date, text: &str) -> Result<()> {
        self.write_text("briefings", &format!("{}.md", day(date)), text)
    }

    /// The committed briefing of `date` as written, or `None` when the
    /// ledger holds none.
    ///
    /// # Errors
    ///
    /// Returns the read failure.
    pub fn briefing(&self, date: Date) -> Result<Option<Vec<u8>>> {
        let path = self
            .root
            .join("briefings")
            .join(format!("{}.md", day(date)));
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::new(format!(
                "cannot read {}: {error}",
                path.display()
            ))),
        }
    }

    /// # Errors
    ///
    /// Returns the write failure.
    pub fn write_index(&self, text: &str) -> Result<()> {
        self.write_text("", "index.md", text)
    }

    /// # Errors
    ///
    /// Returns the write failure.
    pub fn write_readme(&self, text: &str) -> Result<()> {
        self.write_text("", "README.md", text)
    }

    fn write_text(&self, directory: &str, name: &str, text: &str) -> Result<()> {
        let directory = self.root.join(directory);
        make_directory(&directory)?;
        json::write_text_atomic(&directory.join(name), text)
    }

    /// Where the triage record of `issue` in `rid` is kept.
    ///
    /// # Errors
    ///
    /// Returns an error when `rid` or `issue` cannot name a file.
    pub fn triage_path(&self, rid: &str, issue: &str) -> Result<PathBuf> {
        Ok(self
            .root
            .join("issues")
            .join(rid_segment(rid)?)
            .join(format!("{}.json", segment(issue)?)))
    }

    fn escalation_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.root.join("escalations").join(segment(id)?))
    }

    fn journal_path(&self, date: Date) -> PathBuf {
        self.root.join("runs").join(format!("{}.json", day(date)))
    }
}

/// Reads the record at `path`, or `None` when there is no such file. A record
/// of another `format_version` is refused before its fields are read, so a
/// newer file reports its version rather than an unknown field.
fn read_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::new(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    let name = path.display().to_string();
    let value: serde_json::Value = json::parse(&bytes, &name).map_err(Error::new)?;
    match value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(version) if version == u64::from(FORMAT_VERSION) => {}
        Some(version) => {
            return Err(Error::new(format!(
                "{name}: format_version {version} is not known; this docket reads {FORMAT_VERSION}"
            )));
        }
        None => {
            return Err(Error::new(format!(
                "{name}: format_version is missing or not a number"
            )));
        }
    }
    let record = serde_path_to_error::deserialize(value)
        .map_err(|error| Error::new(format!("{name} is not valid: {error}")))?;
    Ok(Some(record))
}

fn write_record(path: &Path, record: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        make_directory(parent)?;
    }
    json::write_atomic(path, record)
}

/// Every record file in `directory` that `wanted` accepts by name, in name
/// order; none when the directory does not exist.
fn read_all<T: DeserializeOwned>(directory: &Path, wanted: fn(&str) -> bool) -> Result<Vec<T>> {
    let mut records = Vec::new();
    for name in entry_names(directory)? {
        if wanted(&name) {
            records.extend(read_record(&directory.join(name))?);
        }
    }
    Ok(records)
}

/// The names in `directory`, sorted; none when it does not exist.
fn entry_names(directory: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::new(format!(
                "cannot list {}: {error}",
                directory.display()
            )));
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.context(|| format!("cannot list {}", directory.display()))?;
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

fn make_directory(directory: &Path) -> Result<()> {
    fs::create_dir_all(directory).context(|| format!("cannot create {}", directory.display()))
}

/// A RID as a directory name: without its `rad:` scheme.
fn rid_segment(rid: &str) -> Result<&str> {
    segment(rid.strip_prefix("rad:").unwrap_or(rid))
}

/// `name` as one path segment, which must not leave its directory.
fn segment(name: &str) -> Result<&str> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(Error::new(format!(
            "{name:?} cannot name a file in the ledger"
        )));
    }
    Ok(name)
}

fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|found| found == extension)
}

fn day(date: Date) -> String {
    date.format(DATE_FORMAT)
        .expect("a date formats as year-month-day")
}

fn compact(date: Date) -> String {
    date.format(format_description!("[year][month][day]"))
        .expect("a date formats as yearmonthday")
}

/// The human form of an escalation, closing with how to answer it.
fn render_escalation(e: &Escalation) -> String {
    let mut facts = vec![format!("Repository: {}", e.rid)];
    if let Some(issue) = &e.issue {
        facts.push(format!("Issue: {issue}"));
    }
    if let Some(patch) = &e.patch {
        facts.push(format!("Patch: {patch}"));
    }
    facts.push(format!("Raised: {}", day(e.raised)));
    facts.push(format!("Status: {}", status_line(&e.status)));
    let options: Vec<String> = e
        .options
        .iter()
        .map(|option| format!("- {option}"))
        .collect();
    format!(
        "# {}: {}\n\n{}\n\n## Options\n\n{}\n\n## Evidence\n\n{}\n\n## How to answer\n\n{ANSWER_GUIDE}",
        e.id,
        e.decision,
        facts.join("\n"),
        options.join("\n"),
        e.evidence.trim_end(),
    )
}

fn status_line(status: &EscalationStatus) -> String {
    match status {
        EscalationStatus::Standing => "standing".to_string(),
        EscalationStatus::Answered { file, applied } => {
            format!("answered by {file}, applied {}", day(*applied))
        }
        EscalationStatus::Unreadable { file, problem } => {
            format!("answer {file} is unreadable: {problem}")
        }
        EscalationStatus::Withdrawn => "withdrawn".to_string(),
    }
}

/// The operator's instructions, in the format the answer reader parses.
pub(crate) const ANSWER_GUIDE: &str = "\
To answer, write a file `answer-<anything>.md` in the escalation's directory,
`escalations/<id>/`, commit it signed with your key and push the ledger. Its
header is `key: value` lines up to the first blank line; the prose follows.

`decision:` is required and is one of `routine`, `defer`, `route`, `close`
or `withdraw`.

- `defer` also needs `revisit:`, in one of these forms: `after YYYY-MM-DD`,
  `issue-solved <rid> <issue>`, `patch-merged <rid> <patch>`,
  `release-at-least <rid> <version>` or `path-changed <rid> <path> <commit>`.
- `route` also needs `destination:`, the RID of the repository that should
  take the issue.
- For `routine` the prose is the acceptance; for `close` it is the reason.
  Both need it.

No other header key is read: an answer that has one cannot be read, and
neither can one that lacks what its decision needs. Where several answer
files stand, the first in name order that can be read is applied. A
`routine` answer cannot apply to an escalation about a patch, since the works
never merges a patch it escalated: merge it yourself and answer `close`, or
answer `defer`, `route` or `withdraw`.

For example:

    decision: defer
    revisit: after 2026-12-01

    The release comes first.
";

#[cfg(test)]
mod tests {
    use super::super::records::Invalidation;
    use super::super::records::{
        Execution, FollowUp, IssueWrite, Outcome, PriorOutcome, RecordStatus, Revisit, ShipLaunch,
        Step, WriteKind,
    };
    use super::*;
    use time::macros::{date, datetime};

    const RID: &str = "rad:z3ndq6bqb61mu7hUwfwFjZDZNJEJb";

    fn ledger() -> (tempfile::TempDir, Ledger) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        (dir, ledger)
    }

    fn triage_record() -> TriageRecord {
        let deferred = Outcome::Defer {
            reason: "waits for the release".to_string(),
            revisit: Revisit::After {
                date: date!(2026 - 12 - 01),
            },
        };
        TriageRecord {
            format_version: FORMAT_VERSION,
            rid: RID.to_string(),
            issue: "abc123".to_string(),
            title: "A title".to_string(),
            author: "did:key:z6Mk".to_string(),
            judged_at: datetime!(2026-10-25 01:30:00 UTC),
            history_head: "deadbeef".to_string(),
            outcome: Some(Outcome::Routine {
                acceptance: "it works".to_string(),
            }),
            evidence: "read the code".to_string(),
            prior: vec![PriorOutcome {
                judged_at: datetime!(2026-10-24 01:30:00 UTC),
                outcome: deferred,
                invalidated_by: Invalidation::RevisitMet,
            }],
            writes: vec![IssueWrite {
                kind: WriteKind::Resolved {
                    patch: "p1".to_string(),
                    commit: "c1".to_string(),
                },
                at: datetime!(2026-10-25 03:00:00 UTC),
                history_head_after: "feedface".to_string(),
            }],
            execution: Some(Execution {
                worktree: PathBuf::from("/work/wt"),
                step: Step::Ship,
                patch: Some("p1".to_string()),
                reviewed_revision: None,
                merged_commit: None,
                review_rejections: 1,
                check_failures: 0,
                target_moves: 2,
                run: date!(2026 - 10 - 25),
                ship_launch: Some(ShipLaunch {
                    revision: "r1".to_string(),
                    already_reviewed: false,
                }),
            }),
            follow_ups: vec![FollowUp {
                title: "More".to_string(),
                description: "Later".to_string(),
                opened_as: None,
            }],
            status: RecordStatus::Open,
            standing_listed: Some(date!(2026 - 10 - 20)),
        }
    }

    fn escalation(id: &str) -> Escalation {
        Escalation {
            format_version: FORMAT_VERSION,
            id: id.to_string(),
            rid: RID.to_string(),
            issue: Some("abc123".to_string()),
            raised: date!(2026 - 10 - 25),
            decision: "Whether to change the contract".to_string(),
            options: vec!["change it".to_string(), "leave it".to_string()],
            evidence: "The contract says so.".to_string(),
            patch: None,
            status: EscalationStatus::Standing,
        }
    }

    fn journal(date: Date) -> RunJournal {
        RunJournal {
            format_version: FORMAT_VERSION,
            date,
            started_at: datetime!(2026-10-25 01:00:00 UTC),
            deadline_at: datetime!(2026-10-25 06:00:00 UTC),
            stages: Vec::new(),
            launches: Vec::new(),
            completions: Vec::new(),
            unfinished: Vec::new(),
            due_deferrals: Vec::new(),
            unknown_answers: Vec::new(),
            notices: Vec::new(),
            environment: Vec::new(),
            measurements: None,
            complete: false,
            folded_into: None,
        }
    }

    #[test]
    fn a_triage_record_round_trips_through_the_store() {
        let (dir, ledger) = ledger();
        let record = triage_record();
        ledger.write_triage(&record).unwrap();
        assert_eq!(ledger.triage(RID, "abc123").unwrap(), Some(record.clone()));
        assert_eq!(ledger.triages(RID).unwrap(), vec![record]);
        let stored = dir
            .path()
            .join("issues/z3ndq6bqb61mu7hUwfwFjZDZNJEJb/abc123.json");
        let text = fs::read_to_string(stored).unwrap();
        assert!(
            text.contains("\"judged_at\": \"2026-10-25T01:30:00Z\""),
            "{text}"
        );
        assert!(
            text.contains("\"standing_listed\": \"2026-10-20\""),
            "{text}"
        );
    }

    #[test]
    fn a_missing_record_reads_as_none() {
        let (_dir, ledger) = ledger();
        assert_eq!(ledger.triage(RID, "none").unwrap(), None);
        assert!(ledger.triages(RID).unwrap().is_empty());
        assert_eq!(ledger.escalation("esc-20261025-1").unwrap(), None);
        assert!(ledger.escalations().unwrap().is_empty());
        assert_eq!(ledger.journal(date!(2026 - 10 - 25)).unwrap(), None);
        assert!(ledger.journals().unwrap().is_empty());
    }

    #[test]
    fn a_record_with_another_format_version_is_refused() {
        let (dir, ledger) = ledger();
        ledger.write_triage(&triage_record()).unwrap();
        let path = dir
            .path()
            .join("issues/z3ndq6bqb61mu7hUwfwFjZDZNJEJb/abc123.json");
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace("\"format_version\": 1", "\"format_version\": 2")
            .replace("\"title\"", "\"added_later\": true,\n  \"title\"");
        fs::write(&path, text).unwrap();
        let error = ledger.triage(RID, "abc123").unwrap_err().to_string();
        assert!(error.contains("format_version 2"), "{error}");
        let error = ledger.triages(RID).unwrap_err().to_string();
        assert!(error.contains("format_version 2"), "{error}");
    }

    #[test]
    fn a_record_with_an_unknown_field_is_refused() {
        let (dir, ledger) = ledger();
        ledger
            .write_journal(&journal(date!(2026 - 10 - 25)))
            .unwrap();
        let path = dir.path().join("runs/2026-10-25.json");
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace("\"complete\"", "\"surprise\": 1,\n  \"complete\"");
        fs::write(&path, text).unwrap();
        let error = ledger
            .journal(date!(2026 - 10 - 25))
            .unwrap_err()
            .to_string();
        assert!(error.contains("surprise"), "{error}");
    }

    #[test]
    fn escalation_ids_count_up_within_a_date() {
        let (_dir, ledger) = ledger();
        let day = date!(2026 - 10 - 25);
        assert_eq!(ledger.next_escalation_id(day).unwrap(), "esc-20261025-1");
        ledger
            .write_escalation(&escalation("esc-20261025-1"))
            .unwrap();
        assert_eq!(ledger.next_escalation_id(day).unwrap(), "esc-20261025-2");
        ledger
            .write_escalation(&escalation("esc-20261025-2"))
            .unwrap();
        ledger
            .write_escalation(&escalation("esc-20261025-10"))
            .unwrap();
        assert_eq!(ledger.next_escalation_id(day).unwrap(), "esc-20261025-11");
        assert_eq!(
            ledger.next_escalation_id(date!(2026 - 10 - 26)).unwrap(),
            "esc-20261026-1"
        );
    }

    #[test]
    fn escalations_are_listed_in_id_order_and_stray_files_are_ignored() {
        let (dir, ledger) = ledger();
        ledger
            .write_escalation(&escalation("esc-20261025-2"))
            .unwrap();
        ledger
            .write_escalation(&escalation("esc-20261025-1"))
            .unwrap();
        fs::write(dir.path().join("escalations/stray.md"), "x").unwrap();
        let ids: Vec<_> = ledger
            .escalations()
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["esc-20261025-1", "esc-20261025-2"]);
    }

    #[test]
    fn writing_an_escalation_renders_its_human_form() {
        let (dir, ledger) = ledger();
        let mut e = escalation("esc-20261025-1");
        ledger.write_escalation(&e).unwrap();
        let path = dir.path().join("escalations/esc-20261025-1/escalation.md");
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# esc-20261025-1: Whether to change the contract\n"),
            "{text}"
        );
        for expected in [
            "Issue: abc123",
            "- change it\n- leave it",
            "The contract says so.",
            "answer-<anything>.md",
            "`decision:` is required",
            "release-at-least <rid> <version>",
            "path-changed <rid> <path> <commit>",
            "`destination:`",
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
        e.status = EscalationStatus::Withdrawn;
        ledger.write_escalation(&e).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("Status: withdrawn")
        );
        assert_eq!(ledger.escalation(&e.id).unwrap(), Some(e));
    }

    #[test]
    fn answer_files_are_sorted_by_name() {
        let (dir, ledger) = ledger();
        ledger
            .write_escalation(&escalation("esc-20261025-1"))
            .unwrap();
        let directory = dir.path().join("escalations/esc-20261025-1");
        fs::write(directory.join("answer-b.md"), "second").unwrap();
        fs::write(directory.join("answer-a.md"), "first").unwrap();
        fs::write(directory.join("notes.md"), "not an answer").unwrap();
        assert_eq!(
            ledger.answer_files("esc-20261025-1").unwrap(),
            [
                ("answer-a.md".to_string(), "first".to_string()),
                ("answer-b.md".to_string(), "second".to_string())
            ]
        );
        assert!(ledger.answer_files("esc-20261025-9").unwrap().is_empty());
    }

    #[test]
    fn answers_under_an_identifier_with_no_escalation_are_unknown() {
        let (dir, ledger) = ledger();
        ledger
            .write_escalation(&escalation("esc-20261025-1"))
            .unwrap();
        let root = dir.path().join("escalations");
        fs::write(root.join("esc-20261025-1/answer-a.md"), "decision: close\n").unwrap();
        fs::create_dir_all(root.join("esc-20990101-2")).unwrap();
        fs::write(root.join("esc-20990101-2/answer-a.md"), "decision: close\n").unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::write(root.join("stray.md"), "x").unwrap();
        assert_eq!(ledger.unknown_answer_ids().unwrap(), ["esc-20990101-2"]);
    }

    #[test]
    fn an_answer_file_that_is_not_text_does_not_hide_the_others() {
        let (dir, ledger) = ledger();
        ledger
            .write_escalation(&escalation("esc-20261025-1"))
            .unwrap();
        let directory = dir.path().join("escalations/esc-20261025-1");
        fs::write(directory.join("answer-a.md"), "decision: close\n").unwrap();
        fs::write(directory.join("answer-x.md"), [0xff, 0xfe, 0x00, 0x80]).unwrap();
        let answers = ledger.answer_files("esc-20261025-1").unwrap();
        let names: Vec<_> = answers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["answer-a.md", "answer-x.md"]);
        assert_eq!(answers[0].1, "decision: close\n");
        assert!(!answers[1].1.contains("decision:"));
    }

    #[test]
    fn journals_are_stored_by_date_and_listed_oldest_first() {
        let (dir, ledger) = ledger();
        ledger
            .write_journal(&journal(date!(2026 - 10 - 26)))
            .unwrap();
        ledger
            .write_journal(&journal(date!(2026 - 10 - 25)))
            .unwrap();
        assert!(dir.path().join("runs/2026-10-25.json").is_file());
        let dates: Vec<_> = ledger
            .journals()
            .unwrap()
            .into_iter()
            .map(|j| j.date)
            .collect();
        assert_eq!(dates, [date!(2026 - 10 - 25), date!(2026 - 10 - 26)]);
        assert_eq!(
            ledger.journal(date!(2026 - 10 - 26)).unwrap().unwrap().date,
            date!(2026 - 10 - 26)
        );
    }

    #[test]
    fn corrections_text_concatenates_every_file_with_its_heading() {
        let (dir, ledger) = ledger();
        assert_eq!(ledger.corrections_text().unwrap(), "");
        assert_eq!(ledger.corrections_count().unwrap(), 0);
        let directory = dir.path().join("corrections");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("2026-10-26-1.md"), "Second.\n\n").unwrap();
        fs::write(directory.join("2026-10-25-1.md"), "First.").unwrap();
        fs::write(directory.join("other.txt"), "ignored").unwrap();
        assert_eq!(
            ledger.corrections_text().unwrap(),
            "## 2026-10-25-1.md\n\nFirst.\n\n## 2026-10-26-1.md\n\nSecond.\n"
        );
        assert_eq!(ledger.corrections_count().unwrap(), 2);
    }

    #[test]
    fn briefings_the_index_and_the_readme_are_written_where_readers_look() {
        let (dir, ledger) = ledger();
        ledger
            .write_briefing(date!(2026 - 10 - 25), "brief\n")
            .unwrap();
        ledger.write_index("index\n").unwrap();
        ledger.write_readme("readme\n").unwrap();
        for (path, text) in [
            ("briefings/2026-10-25.md", "brief\n"),
            ("index.md", "index\n"),
            ("README.md", "readme\n"),
        ] {
            assert_eq!(fs::read_to_string(dir.path().join(path)).unwrap(), text);
        }
    }

    #[test]
    fn a_name_that_would_leave_its_directory_is_refused() {
        let (_dir, ledger) = ledger();
        assert!(ledger.triage(RID, "../x").is_err());
        assert!(ledger.triage("rad:", "x").is_err());
        assert!(ledger.escalation("a/b").is_err());
    }

    #[test]
    fn a_directory_without_git_is_not_a_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let error = Ledger::open(dir.path()).unwrap_err().to_string();
        assert!(error.contains("holds no .git"), "{error}");
        fs::write(dir.path().join(".git"), "gitdir: elsewhere").unwrap();
        assert!(Ledger::open(dir.path()).is_ok());
    }
}
