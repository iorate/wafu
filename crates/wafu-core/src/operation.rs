use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::config::{SizeFormat, byte_count};
use crate::error::IoError;
use crate::filter::Filter;
use crate::location::{ArchiveFormat, ArchivePath, Location, Passwords};

const LIST_LIMIT: usize = 10;

/// A file operation for the I/O layer to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationSpec {
    pub kind: OperationKind,
    pub sources: Sources,
    /// The destination directory of a copy, move, extraction, or compression.
    pub dest: Option<PathBuf>,
    /// The archive a compression writes.
    pub output: Option<ArchiveOutput>,
}

/// What an operation works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sources {
    /// Full paths, in display order.
    Paths(Vec<PathBuf>),
    /// Entries of one directory inside an archive. For
    /// [`OperationKind::Extract`], each names an archive to unpack.
    Entries(ArchiveEntries),
    /// The directory a [`OperationKind::Find`] searches and what it looks for.
    Find(FindQuery),
    /// What a [`OperationKind::Rename`] renames.
    Renames(Renames),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntries {
    pub archive: PathBuf,
    /// The directory the entries are in.
    pub path: ArchivePath,
    /// In display order.
    pub names: Vec<String>,
    /// The passwords the pane knows for the archive levels of `path`; the
    /// worker asks for any it needs and has not. For
    /// [`OperationKind::Extract`], the archives unpacked are one level past
    /// these.
    pub passwords: Passwords,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveOutput {
    pub format: ArchiveFormat,
    pub name: OsString,
    /// `None` writes without encryption.
    pub password: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renames {
    pub dir: PathBuf,
    /// `(old name, new name)` of each entry of `dir` whose name changes, in
    /// display order.
    pub pairs: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindQuery {
    pub dir: PathBuf,
    /// Applied to the path of each entry below `dir`.
    pub pattern: Filter,
    /// Whether hidden entries are found and hidden directories searched.
    pub show_hidden: bool,
    /// How many matches the find collects before it stops.
    pub max_matches: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Copy,
    Move,
    Delete,
    Trash,
    /// Unpacks whole archives, files or entries of an archive, into the
    /// destination, each into a directory named after it when `into_dir`.
    Extract {
        into_dir: bool,
    },
    /// Packs the sources into one archive in the destination.
    Compress,
    /// Unpacks archive entries into a fresh temporary directory, to hand to
    /// another program.
    ExtractToTemp,
    /// Adds up the sizes of the files in the sources, without following links.
    CalculateSize,
    /// Adds up the space the files in the sources take up on disk, without
    /// following links.
    CalculateSizeOnDisk,
    /// Collects the entries below a directory that match a pattern, without
    /// following links.
    Find,
    /// Renames entries of one directory, in an order that frees each new name
    /// before it is taken.
    Rename,
}

/// What the I/O layer reports while an operation runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationEvent {
    /// The item being worked on and the number of items finished so far.
    Progress {
        current: PathBuf,
        done: usize,
    },
    /// `sources[index]` was handled completely, with nothing skipped under it.
    /// For [`Sources::Renames`], `index` is into `pairs`.
    ItemDone {
        index: usize,
    },
    /// Something under `sources[index]` was handled, but not all of it, by
    /// the time the operation left it. Making directories alone does not
    /// count.
    ItemPartly {
        index: usize,
    },
    /// An entry under `sources[item]` was left out, or met a conflict that was
    /// settled. `path` is relative to where the sources are: the directory
    /// holding `sources[item]` for [`Sources::Paths`], the `path` of
    /// [`Sources::Entries`]. The path of an entry of an archive that is
    /// unpacked whole starts with the archive's name (`a.zip:/dir/x.txt`).
    /// `dest` is where the sources go: the destination, or the directory an
    /// extraction makes for the archive.
    Entry {
        item: usize,
        path: PathBuf,
        dest: PathBuf,
        fate: EntryFate,
    },
    /// Where a compression writes its archive, once a conflict there is
    /// answered, and whether it replaces what is there. Not reported when the
    /// conflict is skipped.
    Output {
        path: PathBuf,
        replace: bool,
    },
    /// A rename failed partway through renaming the items at `cycle` (indices
    /// into `pairs`), each of which takes the old name of another: the item at
    /// `left` is under the temporary name `temp`, and the others in `cycle` may
    /// or may not have been renamed. Reported just before
    /// [`Outcome::Failed`], and only once something in the cycle was renamed.
    CycleBroken {
        cycle: Vec<usize>,
        left: usize,
        temp: String,
    },
    /// A find could not read the entry at `path` and goes on without it.
    Unreadable {
        path: PathBuf,
        error: IoError,
    },
    /// `dest` exists; the worker waits for a reply.
    Conflict {
        source: PathBuf,
        dest: PathBuf,
    },
    /// What the worker reads is encrypted in the archive at `level` of the
    /// sources (see [`Passwords`]), shown as `archive`; the worker waits for a
    /// password. `retry` means the one it was given was wrong.
    NeedPassword {
        archive: PathBuf,
        level: usize,
        retry: bool,
    },
    /// Where an `ExtractToTemp` puts its entries. Reported once, first.
    TempDir(PathBuf),
    Finished(Outcome),
}

/// How an operation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `skipped` counts the files, links, and directories left out.
    Completed {
        skipped: usize,
    },
    Cancelled,
    /// The end of a `Find`, sorted by path. `truncated` means it stopped at
    /// the most it collects.
    Found {
        paths: Vec<PathBuf>,
        truncated: bool,
    },
    /// The end of a `CalculateSize` or a `CalculateSizeOnDisk`. Links count
    /// as nothing, and `unreadable` entries were left out of the counts with
    /// what is under them.
    Measured {
        files: usize,
        directories: usize,
        bytes: u64,
        unreadable: usize,
    },
    Failed {
        path: PathBuf,
        error: IoError,
    },
}

/// What became of an entry that was left out or met a conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryFate {
    /// Left out, as a conflict was answered.
    Skipped,
    /// Left out because it could not be written.
    Unwritable(IoError),
    /// Written in the place of what was there.
    Replaced,
    /// Written under the name a conflict was answered with.
    Renamed(OsString),
}

/// The answer to a conflict or a password request, or a cancellation at any time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Overwrite {
        all: bool,
    },
    Skip {
        all: bool,
    },
    /// Another name in the same directory.
    Rename(OsString),
    Password(String),
    Cancel,
}

impl OperationKind {
    /// The verb for a line saying the operation cannot be done: `Cannot copy`.
    #[must_use]
    pub fn verb(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Move => "move",
            Self::Delete => "delete",
            Self::Trash => "trash",
            Self::Extract { .. } | Self::ExtractToTemp => "extract",
            Self::Compress => "compress",
            Self::CalculateSize | Self::CalculateSizeOnDisk => "calculate size of",
            Self::Find => "search",
            Self::Rename => "rename",
        }
    }

    /// The title of the progress popup.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Delete => "Deleting",
            Self::Trash => "Moving to trash",
            Self::Extract { .. } | Self::ExtractToTemp => "Extracting",
            Self::Compress => "Compressing",
            Self::CalculateSize => "Calculating size",
            Self::CalculateSizeOnDisk => "Calculating size on disk",
            Self::Find => "Finding",
            Self::Rename => "Renaming",
        }
    }

    /// The word after the count in the progress popup: `3 done`.
    #[must_use]
    pub fn progress(self) -> &'static str {
        match self {
            Self::Find => "found",
            _ => "done",
        }
    }

    fn past(self) -> &'static str {
        match self {
            Self::Copy => "Copied",
            Self::Move | Self::Trash => "Moved",
            Self::Delete => "Deleted",
            Self::Extract { .. } | Self::ExtractToTemp => "Extracted",
            Self::Compress => "Compressed",
            Self::CalculateSize | Self::CalculateSizeOnDisk => "Calculated",
            Self::Find => "Found",
            Self::Rename => "Renamed",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Delete => "Delete",
            Self::Trash => "Trash",
            Self::Extract { .. } | Self::ExtractToTemp => "Extract",
            Self::Compress => "Compress",
            Self::CalculateSize | Self::CalculateSizeOnDisk => "Size calculation",
            Self::Find => "Find",
            Self::Rename => "Rename",
        }
    }
}

impl EntryFate {
    fn verb(&self) -> &'static str {
        match self {
            Self::Skipped | Self::Unwritable(_) => "Skipped",
            Self::Replaced => "Replaced",
            Self::Renamed(_) => "Renamed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OperationLog {
    kind: OperationKind,
    from: Location,
    dest: Option<PathBuf>,
    // In the order the lines list them.
    names: Vec<String>,
    pasted: Option<Vec<PathBuf>>,
    output: Option<PathBuf>,
    pattern: Option<String>,
    done: Vec<bool>,
    partly: Vec<bool>,
    entries: Vec<EntryRecord>,
    written: Option<(PathBuf, bool)>,
    unreadable: Vec<(PathBuf, IoError)>,
    // The old name of the item a failed rename left under a temporary name,
    // and that name.
    left: Option<(String, String)>,
}

impl OperationLog {
    pub(crate) fn new(
        kind: OperationKind,
        from: Location,
        dest: Option<PathBuf>,
        names: Vec<String>,
    ) -> Self {
        Self {
            kind,
            from,
            dest,
            done: vec![false; names.len()],
            partly: vec![false; names.len()],
            names,
            pasted: None,
            output: None,
            pattern: None,
            entries: Vec::new(),
            written: None,
            unreadable: Vec::new(),
            left: None,
        }
    }

    pub(crate) fn set_names(&mut self, names: Vec<String>) {
        self.names = names;
    }

    pub(crate) fn set_pasted(&mut self, sources: Vec<PathBuf>) {
        self.pasted = Some(sources);
    }

    pub(crate) fn set_output(&mut self, output: PathBuf) {
        self.output = Some(output);
    }

    pub(crate) fn set_pattern(&mut self, pattern: String) {
        self.pattern = Some(pattern);
    }

    pub(crate) fn set_left(&mut self, old: String, temp: String) {
        self.left = Some((old, temp));
    }

    pub(crate) fn record(&mut self, event: &OperationEvent) {
        match event {
            OperationEvent::ItemDone { index } => {
                if let Some(done) = self.done.get_mut(*index) {
                    *done = true;
                }
            }
            OperationEvent::ItemPartly { index } => {
                if let Some(partly) = self.partly.get_mut(*index) {
                    *partly = true;
                }
            }
            OperationEvent::Entry {
                item,
                path,
                dest,
                fate,
            } => self.entries.push(EntryRecord {
                item: *item,
                path: path.clone(),
                dest: dest.clone(),
                fate: fate.clone(),
            }),
            OperationEvent::Output { path, replace } => {
                self.written = Some((path.clone(), *replace));
            }
            OperationEvent::Unreadable { path, error } => {
                self.unreadable.push((path.clone(), error.clone()));
            }
            OperationEvent::Progress { .. }
            | OperationEvent::CycleBroken { .. }
            | OperationEvent::Conflict { .. }
            | OperationEvent::NeedPassword { .. }
            | OperationEvent::TempDir(_)
            | OperationEvent::Finished(_) => {}
        }
    }

    pub(crate) fn lines(&self, outcome: &Outcome) -> Vec<String> {
        let (verb, past, noun) = self.words();
        let reason = match outcome {
            Outcome::Cancelled => Some(format!("{noun} cancelled")),
            Outcome::Failed { path, error } => {
                let left = self
                    .left
                    .as_ref()
                    .map(|(old, temp)| format!(" ({old} left as {temp})"))
                    .unwrap_or_default();
                Some(format!("Cannot {verb} {}: {error}{left}", path.display()))
            }
            Outcome::Completed { .. } | Outcome::Found { .. } | Outcome::Measured { .. } => None,
        };
        let mut lines = Vec::new();
        match (outcome, self.kind) {
            (
                Outcome::Measured {
                    files,
                    directories,
                    bytes,
                    unreadable,
                },
                _,
            ) => lines.push(self.size_line(*files, *directories, *bytes, *unreadable)),
            (Outcome::Found { paths, truncated }, _) => {
                self.unreadable_lines(&mut lines);
                if *truncated {
                    let count = paths.len();
                    let unit = plural(count, "match", "matches");
                    let pattern = self.pattern.as_deref().unwrap_or_default();
                    lines.push(format!(
                        "{noun} stopped at {count} {unit} for \"{pattern}\" in {}",
                        self.from
                    ));
                }
            }
            (
                _,
                OperationKind::Find
                | OperationKind::CalculateSize
                | OperationKind::CalculateSizeOnDisk,
            ) => lines.extend(reason),
            (_, OperationKind::Compress) => match reason {
                Some(reason) => lines.push(reason),
                None => self.compressed_lines(&mut lines),
            },
            _ => {
                let place = self.place();
                let names = self.shown_names(place.as_deref());
                let whereabouts = self.whereabouts(place.as_deref());
                self.entry_lines(place.as_deref(), &mut lines);
                lines.extend(reason);
                let done = pick(&names, &self.done);
                if !done.is_empty() {
                    let subject = Subject::of(&done, names.len());
                    lines.push(format!("{past} {subject}{whereabouts}"));
                }
                let partly = pick(&names, &self.partly);
                if !partly.is_empty() {
                    let past = past.to_lowercase();
                    let subject = Subject::all(&partly);
                    lines.push(format!("Partly {past} {subject}{whereabouts}"));
                }
            }
        }
        lines
    }

    fn words(&self) -> (&'static str, &'static str, &'static str) {
        if self.pasted.is_some() {
            ("paste", "Pasted", "Paste")
        } else {
            (self.kind.verb(), self.kind.past(), self.kind.noun())
        }
    }

    // Where the sources are, or `None` for a paste from several directories,
    // whose names are then full paths.
    fn place(&self) -> Option<String> {
        let Some(sources) = &self.pasted else {
            return Some(self.from.to_string());
        };
        let dir = sources.first()?.parent()?;
        sources
            .iter()
            .all(|source| source.parent() == Some(dir))
            .then(|| dir.display().to_string())
    }

    fn shown_names(&self, place: Option<&str>) -> Vec<String> {
        match (&self.pasted, place) {
            (Some(sources), None) => sources
                .iter()
                .map(|source| source.display().to_string())
                .collect(),
            _ => self.names.clone(),
        }
    }

    fn whereabouts(&self, place: Option<&str>) -> String {
        let from = place
            .map(|place| format!(" from {place}"))
            .unwrap_or_default();
        match self.kind {
            OperationKind::Delete => from,
            OperationKind::Trash => format!("{from} to the trash"),
            OperationKind::Rename => format!(" in {}", self.from),
            _ => format!("{from} to {}", self.dest().display()),
        }
    }

    fn dest(&self) -> &Path {
        self.dest.as_deref().unwrap_or(Path::new(""))
    }

    fn entry_lines(&self, place: Option<&str>, lines: &mut Vec<String>) {
        // An entry of an archive on disk is named inside the archive, which
        // stands for where it came from.
        let unpacked =
            matches!(self.kind, OperationKind::Extract { .. }) && !self.from.in_archive();
        let entry_from = place
            .filter(|_| !unpacked)
            .map(|place| format!(" from {place}"))
            .unwrap_or_default();
        let more_from = place
            .map(|place| format!(" from {place}"))
            .unwrap_or_default();
        for verb in ["Skipped", "Replaced", "Renamed"] {
            let entries: Vec<&EntryRecord> = self
                .entries
                .iter()
                .filter(|entry| entry.fate.verb() == verb)
                .collect();
            for entry in entries.iter().take(LIST_LIMIT) {
                let path = self.entry_path(entry, place);
                let path = path.display();
                let to = entry.dest.display();
                lines.push(match &entry.fate {
                    EntryFate::Skipped => {
                        format!("{verb} {path}{entry_from} to {to}: already exists")
                    }
                    EntryFate::Unwritable(error) => {
                        format!("{verb} {path}{entry_from} to {to}: {error}")
                    }
                    EntryFate::Replaced => format!("{verb} {path}{entry_from} to {to}"),
                    EntryFate::Renamed(name) => format!(
                        "{verb} {path} \u{2192} {}{entry_from} to {to}",
                        name.to_string_lossy()
                    ),
                });
            }
            let more = entries.len().saturating_sub(LIST_LIMIT);
            if more > 0 {
                let unit = plural(more, "entry", "entries");
                lines.push(format!(
                    "{verb} {more} more {unit}{more_from} to {}",
                    self.dest().display()
                ));
            }
        }
    }

    fn entry_path(&self, entry: &EntryRecord, place: Option<&str>) -> PathBuf {
        match (&self.pasted, place) {
            (Some(sources), None) => sources
                .get(entry.item)
                .and_then(|source| source.parent())
                .map_or_else(|| entry.path.clone(), |dir| dir.join(&entry.path)),
            _ => entry.path.clone(),
        }
    }

    fn compressed_lines(&self, lines: &mut Vec<String>) {
        let subject = Subject::all(self.names.as_slice());
        let from = &self.from;
        let Some((path, replace)) = &self.written else {
            let output = self.output.as_deref().unwrap_or(Path::new(""));
            lines.push(format!(
                "Skipped {subject} from {from} to {}: already exists",
                output.display()
            ));
            return;
        };
        if *replace {
            lines.push(format!("Replaced {}", path.display()));
        }
        lines.push(format!(
            "Compressed {subject} from {from} to {}",
            path.display()
        ));
    }

    fn size_line(&self, files: usize, directories: usize, bytes: u64, unreadable: usize) -> String {
        let size = if self.kind == OperationKind::CalculateSizeOnDisk {
            "Size on disk"
        } else {
            "Size"
        };
        let human = if bytes >= 1024 {
            format!(" ({}B)", SizeFormat::Human.format(bytes))
        } else {
            String::new()
        };
        let unreadable = if unreadable > 0 {
            format!(" ({unreadable} unreadable)")
        } else {
            String::new()
        };
        format!(
            "{size} of {} in {}: {}{human}, {directories} {}, {files} {}{unreadable}",
            Subject::all(self.names.as_slice()),
            self.from,
            byte_count(bytes),
            plural(directories, "directory", "directories"),
            plural(files, "file", "files"),
        )
    }

    fn unreadable_lines(&self, lines: &mut Vec<String>) {
        for (path, error) in self.unreadable.iter().take(LIST_LIMIT) {
            lines.push(format!("Skipped {}: {error}", path.display()));
        }
        let more = self.unreadable.len().saturating_sub(LIST_LIMIT);
        if more > 0 {
            let unit = plural(more, "entry", "entries");
            lines.push(format!("Skipped {more} more {unit} in {}", self.from));
        }
    }
}

pub(crate) struct Subject<'a, T> {
    items: &'a [T],
    // How many items were chosen, when `items` are some of them.
    of: usize,
}

impl<'a, T> Subject<'a, T> {
    pub(crate) fn all(items: &'a [T]) -> Self {
        Self {
            items,
            of: items.len(),
        }
    }

    pub(crate) fn of(items: &'a [T], of: usize) -> Self {
        Self { items, of }
    }
}

impl<T: fmt::Display> fmt::Display for Subject<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.items.len();
        if let [item] = self.items
            && self.of <= 1
        {
            return write!(f, "{item}");
        }
        if count < self.of {
            write!(f, "{count} of {} items (", self.of)?;
        } else {
            write!(f, "{count} items (")?;
        }
        for (index, item) in self.items.iter().take(LIST_LIMIT).enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{item}")?;
        }
        if count > LIST_LIMIT {
            write!(f, ", and {} more", count - LIST_LIMIT)?;
        }
        f.write_str(")")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntryRecord {
    item: usize,
    path: PathBuf,
    dest: PathBuf,
    fate: EntryFate,
}

pub(crate) fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

fn pick<'a>(names: &'a [String], flags: &[bool]) -> Vec<&'a String> {
    names
        .iter()
        .zip(flags)
        .filter_map(|(name, &flag)| flag.then_some(name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_names_one_item_and_lists_several_up_to_the_limit() {
        let names: Vec<String> = (1..=12).map(|n| format!("f{n}")).collect();

        assert_eq!(Subject::all(&names[..1]).to_string(), "f1");
        assert_eq!(Subject::all(&names[..2]).to_string(), "2 items (f1, f2)");
        assert_eq!(
            Subject::all(&names[..10]).to_string(),
            "10 items (f1, f2, f3, f4, f5, f6, f7, f8, f9, f10)"
        );
        assert_eq!(
            Subject::all(&names[..11]).to_string(),
            "11 items (f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, and 1 more)"
        );
        assert_eq!(
            Subject::all(names.as_slice()).to_string(),
            "12 items (f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, and 2 more)"
        );
    }

    #[test]
    fn a_subject_of_some_of_the_items_says_how_many_were_chosen() {
        let names: Vec<String> = (1..=12).map(|n| format!("f{n}")).collect();

        assert_eq!(Subject::of(&names[..1], 3).to_string(), "1 of 3 items (f1)");
        assert_eq!(
            Subject::of(&names[..2], 5).to_string(),
            "2 of 5 items (f1, f2)"
        );
        assert_eq!(
            Subject::of(&names[..11], 20).to_string(),
            "11 of 20 items (f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, and 1 more)"
        );
        assert_eq!(Subject::of(&names[..1], 1).to_string(), "f1");
    }

    #[test]
    fn a_completed_operation_says_what_it_did_from_where_to_where() {
        let line = |kind| done(log(kind, &["a"]), &[0]).lines(&completed());

        assert_eq!(line(OperationKind::Copy), ["Copied a from /s to /d"]);
        assert_eq!(line(OperationKind::Move), ["Moved a from /s to /d"]);
        assert_eq!(
            line(OperationKind::Extract { into_dir: true }),
            ["Extracted a from /s to /d"]
        );
        assert_eq!(line(OperationKind::Delete), ["Deleted a from /s"]);
        assert_eq!(line(OperationKind::Trash), ["Moved a from /s to the trash"]);
        assert_eq!(line(OperationKind::Rename), ["Renamed a in /s"]);
    }

    #[test]
    fn the_place_inside_an_archive_is_the_archive_and_the_path_in_it() {
        let from = Location::archive_root(PathBuf::from("/s/a.zip"), Some(ArchiveFormat::Zip))
            .child("dir");
        let log = done(
            OperationLog::new(
                OperationKind::Copy,
                from,
                Some(PathBuf::from("/d")),
                vec!["b.txt".to_owned()],
            ),
            &[0],
        );

        assert_eq!(
            log.lines(&completed()),
            ["Copied b.txt from a.zip:/dir to /d"]
        );
    }

    #[test]
    fn items_not_done_are_left_out_of_the_summary() {
        let log = done(log(OperationKind::Move, &["a", "b", "c"]), &[0, 2]);

        assert_eq!(
            log.lines(&completed()),
            ["Moved 2 of 3 items (a, c) from /s to /d"]
        );
    }

    #[test]
    fn nothing_done_makes_no_summary() {
        let log = log(OperationKind::Move, &["a", "b"]);

        assert_eq!(log.lines(&completed()), Vec::<String>::new());
    }

    #[test]
    fn items_partly_done_follow_the_summary() {
        let mut log = done(log(OperationKind::Move, &["a", "b", "c", "d"]), &[0]);
        log.record(&OperationEvent::ItemPartly { index: 1 });
        log.record(&OperationEvent::ItemPartly { index: 3 });

        assert_eq!(
            log.lines(&completed()),
            [
                "Moved 1 of 4 items (a) from /s to /d",
                "Partly moved 2 items (b, d) from /s to /d",
            ]
        );
    }

    #[test]
    fn a_stop_is_said_before_what_was_done() {
        let mut log = done(log(OperationKind::Copy, &["a", "b", "c"]), &[0]);
        log.record(&OperationEvent::ItemPartly { index: 1 });
        let failed = Outcome::Failed {
            path: PathBuf::from("/s/b/x"),
            error: IoError::new("denied"),
        };

        assert_eq!(
            log.lines(&failed),
            [
                "Cannot copy /s/b/x: denied",
                "Copied 1 of 3 items (a) from /s to /d",
                "Partly copied b from /s to /d",
            ]
        );
        assert_eq!(
            log.lines(&Outcome::Cancelled),
            [
                "Copy cancelled",
                "Copied 1 of 3 items (a) from /s to /d",
                "Partly copied b from /s to /d",
            ]
        );
    }

    #[test]
    fn a_failed_rename_says_which_item_it_left_under_a_temporary_name() {
        let mut log = done(
            log(OperationKind::Rename, &["a \u{2192} b", "b \u{2192} a"]),
            &[],
        );
        log.set_left("a".to_owned(), "t.tmp".to_owned());

        assert_eq!(
            log.lines(&Outcome::Failed {
                path: PathBuf::from("/s/t.tmp"),
                error: IoError::new("busy"),
            }),
            ["Cannot rename /s/t.tmp: busy (a left as t.tmp)"]
        );
    }

    #[test]
    fn a_paste_from_one_directory_says_it_and_one_from_several_gives_full_paths() {
        let paste = |sources: &[&str]| {
            let mut log = done(log(OperationKind::Copy, &["x", "y"]), &[0, 1]);
            log.set_pasted(sources.iter().map(PathBuf::from).collect());
            log
        };

        assert_eq!(
            paste(&["/a/x", "/a/y"]).lines(&completed()),
            ["Pasted 2 items (x, y) from /a to /d"]
        );
        assert_eq!(
            paste(&["/a/x", "/b/y"]).lines(&completed()),
            ["Pasted 2 items (/a/x, /b/y) to /d"]
        );
        assert_eq!(
            paste(&["/a/x"]).lines(&Outcome::Cancelled)[0],
            "Paste cancelled"
        );
        assert_eq!(
            paste(&["/a/x"]).lines(&Outcome::Failed {
                path: PathBuf::from("/a/x"),
                error: IoError::new("busy"),
            })[0],
            "Cannot paste /a/x: busy"
        );
    }

    #[test]
    fn entry_lines_come_first_by_verb_in_the_order_they_happened() {
        let mut log = log(OperationKind::Copy, &["docs"]);
        for (name, fate) in [
            ("r1", EntryFate::Replaced),
            ("n1", EntryFate::Renamed(OsString::from("n1 (2)"))),
            ("s1", EntryFate::Skipped),
            ("s2", EntryFate::Unwritable(IoError::new("bad name"))),
            ("r2", EntryFate::Replaced),
        ] {
            log.record(&entry(name, "/d", fate));
        }
        log.record(&OperationEvent::ItemDone { index: 0 });

        assert_eq!(
            log.lines(&completed()),
            [
                "Skipped s1 from /s to /d: already exists",
                "Skipped s2 from /s to /d: bad name",
                "Replaced r1 from /s to /d",
                "Replaced r2 from /s to /d",
                "Renamed n1 \u{2192} n1 (2) from /s to /d",
                "Copied docs from /s to /d",
            ]
        );
    }

    #[test]
    fn entry_lines_stop_at_the_limit_for_each_verb_and_count_the_rest() {
        let mut log = log(OperationKind::Copy, &["docs"]);
        for n in 0..12 {
            log.record(&entry(&format!("s{n}"), "/d", EntryFate::Skipped));
        }
        for n in 0..11 {
            log.record(&entry(&format!("r{n}"), "/d", EntryFate::Replaced));
        }

        let lines = log.lines(&completed());

        assert_eq!(lines.len(), 22);
        assert_eq!(lines[9], "Skipped s9 from /s to /d: already exists");
        assert_eq!(lines[10], "Skipped 2 more entries from /s to /d");
        assert_eq!(lines[11], "Replaced r0 from /s to /d");
        assert_eq!(lines[20], "Replaced r9 from /s to /d");
        assert_eq!(lines[21], "Replaced 1 more entry from /s to /d");
    }

    #[test]
    fn entries_of_an_archive_on_disk_go_to_its_directory_without_a_from() {
        let mut log = log(OperationKind::Extract { into_dir: true }, &["a.zip"]);
        for n in 0..11 {
            log.record(&entry(
                &format!("a.zip:/x{n}"),
                "/d/a",
                EntryFate::Unwritable(IoError::new("unsafe")),
            ));
        }

        let lines = log.lines(&completed());

        assert_eq!(lines[0], "Skipped a.zip:/x0 to /d/a: unsafe");
        assert_eq!(lines[10], "Skipped 1 more entry from /s to /d");
    }

    #[test]
    fn entries_of_an_archive_in_an_archive_say_where_it_is() {
        let from = Location::archive_root(PathBuf::from("/s/a.zip"), Some(ArchiveFormat::Zip));
        let mut log = OperationLog::new(
            OperationKind::Extract { into_dir: false },
            from,
            Some(PathBuf::from("/d")),
            vec!["inner.zip".to_owned()],
        );
        log.record(&entry("inner.zip:/x", "/d", EntryFate::Skipped));

        assert_eq!(
            log.lines(&completed()),
            ["Skipped inner.zip:/x from a.zip:/ to /d: already exists"]
        );
    }

    #[test]
    fn entries_of_a_paste_from_several_directories_are_full_paths() {
        let mut log = log(OperationKind::Copy, &["x", "docs"]);
        log.set_pasted(vec![PathBuf::from("/a/x"), PathBuf::from("/b/docs")]);
        log.record(&OperationEvent::Entry {
            item: 1,
            path: PathBuf::from("docs").join("y"),
            dest: PathBuf::from("/d"),
            fate: EntryFate::Skipped,
        });

        assert_eq!(
            log.lines(&completed()),
            [format!(
                "Skipped {} to /d: already exists",
                Path::new("/b").join("docs").join("y").display()
            )]
        );
    }

    #[test]
    fn a_compression_names_the_archive_it_wrote() {
        let compress = |written: Option<(&str, bool)>| {
            let mut log = done(log(OperationKind::Compress, &["a", "b"]), &[0, 1]);
            log.set_output(PathBuf::from("/d/out.zip"));
            if let Some((path, replace)) = written {
                log.record(&OperationEvent::Output {
                    path: PathBuf::from(path),
                    replace,
                });
            }
            log
        };

        assert_eq!(
            compress(Some(("/d/out.zip", false))).lines(&completed()),
            ["Compressed 2 items (a, b) from /s to /d/out.zip"]
        );
        assert_eq!(
            compress(Some(("/d/out (2).zip", false))).lines(&completed()),
            ["Compressed 2 items (a, b) from /s to /d/out (2).zip"]
        );
        assert_eq!(
            compress(Some(("/d/out.zip", true))).lines(&completed()),
            [
                "Replaced /d/out.zip",
                "Compressed 2 items (a, b) from /s to /d/out.zip",
            ]
        );
        assert_eq!(
            compress(None).lines(&completed()),
            ["Skipped 2 items (a, b) from /s to /d/out.zip: already exists"]
        );
        assert_eq!(
            compress(Some(("/d/out.zip", true))).lines(&Outcome::Failed {
                path: PathBuf::from("/d/out.zip"),
                error: IoError::new("full"),
            }),
            ["Cannot compress /d/out.zip: full"]
        );
    }

    #[test]
    fn a_size_says_where_the_items_are_and_what_they_hold() {
        let measured = |kind, files, directories, bytes, unreadable| {
            log(kind, &["a", "b"]).lines(&Outcome::Measured {
                files,
                directories,
                bytes,
                unreadable,
            })
        };

        assert_eq!(
            measured(OperationKind::CalculateSize, 0, 2, 1024, 0),
            ["Size of 2 items (a, b) in /s: 1,024 bytes (1.0KB), 2 directories, 0 files"]
        );
        assert_eq!(
            measured(OperationKind::CalculateSizeOnDisk, 1, 1, 1023, 3),
            [
                "Size on disk of 2 items (a, b) in /s: 1,023 bytes, 1 directory, 1 file (3 unreadable)"
            ]
        );
    }

    #[test]
    fn a_find_lists_what_it_could_not_read_and_where_it_stopped() {
        let mut log = log(OperationKind::Find, &["/s"]);
        log.set_pattern("*.txt".to_owned());
        for n in 0..11 {
            log.record(&OperationEvent::Unreadable {
                path: PathBuf::from(format!("/s/x{n}")),
                error: IoError::new("denied"),
            });
        }
        let found = |truncated| Outcome::Found {
            paths: vec![PathBuf::from("/s/a.txt")],
            truncated,
        };

        let lines = log.lines(&found(true));
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[0], "Skipped /s/x0: denied");
        assert_eq!(lines[10], "Skipped 1 more entry in /s");
        assert_eq!(lines[11], "Find stopped at 1 match for \"*.txt\" in /s");
        assert_eq!(log.lines(&found(false)).len(), 11);
        assert_eq!(log.lines(&Outcome::Cancelled), ["Find cancelled"]);
    }

    #[test]
    fn a_cancelled_size_says_only_that() {
        assert_eq!(
            log(OperationKind::CalculateSizeOnDisk, &["a"]).lines(&Outcome::Cancelled),
            ["Size calculation cancelled"]
        );
    }

    fn log(kind: OperationKind, names: &[&str]) -> OperationLog {
        OperationLog::new(
            kind,
            Location::new(PathBuf::from("/s")),
            Some(PathBuf::from("/d")),
            names.iter().map(|&name| name.to_owned()).collect(),
        )
    }

    fn done(mut log: OperationLog, indices: &[usize]) -> OperationLog {
        for &index in indices {
            log.record(&OperationEvent::ItemDone { index });
        }
        log
    }

    fn entry(path: &str, dest: &str, fate: EntryFate) -> OperationEvent {
        OperationEvent::Entry {
            item: 0,
            path: PathBuf::from(path),
            dest: PathBuf::from(dest),
            fate,
        }
    }

    fn completed() -> Outcome {
        Outcome::Completed { skipped: 0 }
    }
}
