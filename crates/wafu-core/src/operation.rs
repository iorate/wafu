use std::ffi::{OsStr, OsString};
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
        on: FailedOn,
        /// Whether it was writing where the operation puts things (for an
        /// `ExtractToTemp`, the temporary directory) that failed, rather than
        /// reading or removing the sources.
        at_destination: bool,
        error: IoError,
    },
}

/// What a failed operation failed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedOn {
    /// Nothing narrower than the operation: the archive a compression
    /// writes, the archive the entries are read from, or what comes before
    /// the first item.
    Whole,
    /// `sources[index]` itself rather than an entry under it, such as an
    /// archive to unpack that cannot be opened. For [`Sources::Renames`],
    /// `index` is into `pairs`.
    Item(usize),
    /// An entry under `sources[item]`, with `path` and `dest` as in
    /// [`OperationEvent::Entry`].
    Entry {
        item: usize,
        path: PathBuf,
        dest: PathBuf,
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
            Self::Move | Self::Trash => "move",
            Self::Delete => "delete",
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
            Self::Trash => "Move to the trash",
            Self::Extract { .. } | Self::ExtractToTemp => "Extraction",
            Self::Compress => "Compression",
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
    temp: Option<TempUse>,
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
            temp: None,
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

    pub(crate) fn set_temp(&mut self, temp: TempUse) {
        self.temp = Some(temp);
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
        let place = self.place();
        let place = place.as_deref();
        let names = self.shown_names(place);
        let reason = self.reason(outcome, place, &names);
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
                        "Find stopped at {count} {unit} for \"{pattern}\" in {}",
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
            (_, OperationKind::ExtractToTemp) => {
                self.temp_entry_lines(&mut lines);
                lines.extend(reason);
            }
            (_, OperationKind::Compress) => match reason {
                Some(reason) => lines.push(reason),
                None => self.compressed_lines(&mut lines),
            },
            _ => {
                let past = self.words().1;
                let whereabouts = self.whereabouts(place);
                self.entry_lines(place, &mut lines);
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

    fn reason(&self, outcome: &Outcome, place: Option<&str>, names: &[String]) -> Option<String> {
        let (verb, _, noun) = self.words();
        match outcome {
            Outcome::Cancelled => Some(format!("{noun} cancelled")),
            Outcome::Failed {
                on,
                at_destination,
                error,
            } => {
                if let Some(temp) = &self.temp {
                    return Some(self.temp_failure(temp, on, *at_destination, error));
                }
                let (subject, whereabouts) = match on {
                    FailedOn::Whole => (Subject::all(names).to_string(), self.whereabouts(place)),
                    FailedOn::Item(index) => (
                        names.get(*index).cloned().unwrap_or_default(),
                        self.whereabouts(place),
                    ),
                    FailedOn::Entry { item, path, dest } => (
                        self.entry_path(*item, path, place).display().to_string(),
                        self.entry_whereabouts(place, dest),
                    ),
                };
                let side = if *at_destination && self.goes_to_a_path() {
                    " at the destination"
                } else {
                    ""
                };
                let left = self
                    .left
                    .as_ref()
                    .map(|(old, temp)| format!(" ({old} left as {temp})"))
                    .unwrap_or_default();
                Some(format!(
                    "Cannot {verb} {subject}{whereabouts}: {error}{side}{left}"
                ))
            }
            Outcome::Completed { skipped } => self.temp.as_ref().map(|temp| {
                format!(
                    "Cannot {}: {skipped} {} skipped",
                    self.temp_head(temp),
                    plural(*skipped, "entry was", "entries were")
                )
            }),
            Outcome::Found { .. } | Outcome::Measured { .. } => None,
        }
    }

    fn words(&self) -> (&'static str, &'static str, &'static str) {
        match &self.temp {
            Some(TempUse::Edit) => ("edit", "", "Edit"),
            Some(TempUse::Open) => ("open", "", "Opening"),
            Some(TempUse::Run) => ("run", "", "Run"),
            Some(TempUse::Start(_)) => ("start", "", "Command"),
            None if self.pasted.is_some() => ("paste", "Pasted", "Paste"),
            None => (self.kind.verb(), self.kind.past(), self.kind.noun()),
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
            OperationKind::Rename
            | OperationKind::CalculateSize
            | OperationKind::CalculateSizeOnDisk
            | OperationKind::Find => format!(" in {}", self.from),
            OperationKind::Compress => format!("{from} to {}", self.output_path().display()),
            OperationKind::Copy
            | OperationKind::Move
            | OperationKind::Extract { .. }
            | OperationKind::ExtractToTemp => format!("{from} to {}", self.dest().display()),
        }
    }

    fn entry_whereabouts(&self, place: Option<&str>, dest: &Path) -> String {
        match self.kind {
            OperationKind::Copy
            | OperationKind::Move
            | OperationKind::Extract { .. }
            | OperationKind::Compress => {
                format!("{} to {}", self.entry_from(place), dest.display())
            }
            OperationKind::Delete
            | OperationKind::Trash
            | OperationKind::ExtractToTemp
            | OperationKind::CalculateSize
            | OperationKind::CalculateSizeOnDisk
            | OperationKind::Find
            | OperationKind::Rename => self.whereabouts(place),
        }
    }

    // An entry of an archive on disk is named inside the archive, which
    // stands for where it came from.
    fn entry_from(&self, place: Option<&str>) -> String {
        let unpacked =
            matches!(self.kind, OperationKind::Extract { .. }) && !self.from.in_archive();
        place
            .filter(|_| !unpacked)
            .map(|place| format!(" from {place}"))
            .unwrap_or_default()
    }

    fn goes_to_a_path(&self) -> bool {
        matches!(
            self.kind,
            OperationKind::Copy
                | OperationKind::Move
                | OperationKind::Extract { .. }
                | OperationKind::Compress
        )
    }

    fn dest(&self) -> &Path {
        self.dest.as_deref().unwrap_or(Path::new(""))
    }

    fn output_path(&self) -> &Path {
        self.written
            .as_ref()
            .map(|(path, _)| path.as_path())
            .or(self.output.as_deref())
            .unwrap_or(Path::new(""))
    }

    fn entry_lines(&self, place: Option<&str>, lines: &mut Vec<String>) {
        let entry_from = self.entry_from(place);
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
                let path = self.entry_path(entry.item, &entry.path, place);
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
                        renamed(&path.to_string(), name)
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

    fn entry_path(&self, item: usize, path: &Path, place: Option<&str>) -> PathBuf {
        match (&self.pasted, place) {
            (Some(sources), None) => sources
                .get(item)
                .and_then(|source| source.parent())
                .map_or_else(|| path.to_path_buf(), |dir| dir.join(path)),
            _ => path.to_path_buf(),
        }
    }

    fn temp_head(&self, temp: &TempUse) -> String {
        if let TempUse::Start(name) = temp {
            return format!(
                "start {name} on {} in {}",
                Subject::all(self.names.as_slice()),
                self.from
            );
        }
        let paths: Vec<String> = self
            .names
            .iter()
            .map(|name| self.from.child_display(OsStr::new(name)))
            .collect();
        format!("{} {}", self.words().0, Subject::all(paths.as_slice()))
    }

    fn temp_failure(
        &self,
        temp: &TempUse,
        on: &FailedOn,
        at_destination: bool,
        error: &IoError,
    ) -> String {
        let failed = match on {
            FailedOn::Whole => None,
            FailedOn::Item(index) => self.names.get(*index).cloned(),
            FailedOn::Entry { path, .. } => Some(path.display().to_string()),
        };
        let prefix = failed
            .filter(|failed| {
                matches!(temp, TempUse::Start(_))
                    && !(self.names.len() == 1 && self.names[0] == *failed)
            })
            .map(|failed| format!("{failed}: "))
            .unwrap_or_default();
        let side = if at_destination {
            " in the temporary directory"
        } else {
            ""
        };
        format!("Cannot {}: {prefix}{error}{side}", self.temp_head(temp))
    }

    fn temp_entry_lines(&self, lines: &mut Vec<String>) {
        let skipped: Vec<(&Path, &IoError)> = self
            .entries
            .iter()
            .filter_map(|entry| match &entry.fate {
                EntryFate::Unwritable(error) => Some((entry.path.as_path(), error)),
                EntryFate::Skipped | EntryFate::Replaced | EntryFate::Renamed(_) => None,
            })
            .collect();
        for (path, error) in skipped.iter().take(LIST_LIMIT) {
            let path = self.from.child_display(path.as_os_str());
            lines.push(format!("Skipped {path}: {error}"));
        }
        let more = skipped.len().saturating_sub(LIST_LIMIT);
        if more > 0 {
            let unit = plural(more, "entry", "entries");
            lines.push(format!("Skipped {more} more {unit} in {}", self.from));
        }
    }

    fn compressed_lines(&self, lines: &mut Vec<String>) {
        let subject = Subject::all(self.names.as_slice());
        let whereabouts = self.whereabouts(Some(&self.from.to_string()));
        let Some((path, replace)) = &self.written else {
            lines.push(format!("Skipped {subject}{whereabouts}: already exists"));
            return;
        };
        if *replace {
            lines.push(format!("Replaced {}", path.display()));
        }
        lines.push(format!("Compressed {subject}{whereabouts}"));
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TempUse {
    Edit,
    Open,
    Run,
    // A program started on them, by the name the log gives it.
    Start(String),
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

// Swaps the name as text, which keeps the separators the path came with:
// those of a place inside an archive are not the platform's.
fn renamed(path: &str, name: &OsStr) -> String {
    let dir = path
        .rfind(std::path::is_separator)
        .map_or("", |end| &path[..=end]);
    format!("{dir}{}", name.to_string_lossy())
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
        let failed = failed_entry(1, &Path::new("b").join("x"), false);

        assert_eq!(
            log.lines(&failed),
            [
                format!(
                    "Cannot copy {} from /s to /d: denied",
                    Path::new("b").join("x").display()
                )
                .as_str(),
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
    fn a_failure_at_the_destination_is_said_only_where_the_line_names_one() {
        let line = |kind| log(kind, &["a"]).lines(&failed_entry(0, Path::new("a"), true));

        assert_eq!(
            line(OperationKind::Copy),
            ["Cannot copy a from /s to /d: denied at the destination"]
        );
        assert_eq!(
            line(OperationKind::Extract { into_dir: false }),
            ["Cannot extract a to /d: denied at the destination"]
        );
        assert_eq!(
            line(OperationKind::Trash),
            ["Cannot move a from /s to the trash: denied"]
        );
        assert_eq!(
            line(OperationKind::Delete),
            ["Cannot delete a from /s: denied"]
        );
    }

    #[test]
    fn a_failure_of_no_one_entry_names_the_items_it_concerns() {
        let failed = |on| Outcome::Failed {
            on,
            at_destination: false,
            error: IoError::new("broken"),
        };
        let from = Location::archive_root(PathBuf::from("/s/a.zip"), Some(ArchiveFormat::Zip))
            .child("dir");
        let from_archive = OperationLog::new(
            OperationKind::Copy,
            from,
            Some(PathBuf::from("/d")),
            vec!["b.txt".to_owned(), "sub".to_owned()],
        );
        let extract = log(
            OperationKind::Extract { into_dir: true },
            &["a.zip", "b.zip"],
        );

        assert_eq!(
            from_archive.lines(&failed(FailedOn::Whole)),
            ["Cannot copy 2 items (b.txt, sub) from a.zip:/dir to /d: broken"]
        );
        assert_eq!(
            from_archive.lines(&failed(FailedOn::Item(1))),
            ["Cannot copy sub from a.zip:/dir to /d: broken"]
        );
        assert_eq!(
            extract.lines(&failed(FailedOn::Item(1))),
            ["Cannot extract b.zip from /s to /d: broken"]
        );
    }

    #[test]
    fn a_failed_entry_of_an_archive_goes_where_its_archive_unpacks() {
        let failed = |path: &str, dest: &str| Outcome::Failed {
            on: FailedOn::Entry {
                item: 0,
                path: PathBuf::from(path),
                dest: PathBuf::from(dest),
            },
            at_destination: true,
            error: IoError::new("full"),
        };
        let on_disk = log(OperationKind::Extract { into_dir: true }, &["a.zip"]);
        let from = Location::archive_root(PathBuf::from("/s/a.zip"), Some(ArchiveFormat::Zip));
        let nested = OperationLog::new(
            OperationKind::Extract { into_dir: true },
            from,
            Some(PathBuf::from("/d")),
            vec!["inner.zip".to_owned()],
        );

        assert_eq!(
            on_disk.lines(&failed("a.zip:/dir/x.txt", "/d/a")),
            ["Cannot extract a.zip:/dir/x.txt to /d/a: full at the destination"]
        );
        assert_eq!(
            nested.lines(&failed("inner.zip:/x/y", "/d/inner")),
            ["Cannot extract inner.zip:/x/y from a.zip:/ to /d/inner: full at the destination"]
        );
    }

    #[test]
    fn a_failed_rename_names_the_pair_and_the_item_left_under_a_temporary_name() {
        let mut log = done(
            log(OperationKind::Rename, &["a \u{2192} b", "b \u{2192} a"]),
            &[],
        );
        log.set_left("a".to_owned(), "t.tmp".to_owned());

        assert_eq!(
            log.lines(&Outcome::Failed {
                on: FailedOn::Item(1),
                at_destination: false,
                error: IoError::new("busy"),
            }),
            ["Cannot rename b \u{2192} a in /s: busy (a left as t.tmp)"]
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
            paste(&["/a/x", "/a/y"]).lines(&failed_entry(1, Path::new("y"), false))[0],
            "Cannot paste y from /a to /d: denied"
        );
        assert_eq!(
            paste(&["/a/x", "/b/y"]).lines(&failed_entry(1, Path::new("y"), false))[0],
            format!(
                "Cannot paste {} to /d: denied",
                Path::new("/b").join("y").display()
            )
        );
    }

    #[test]
    fn entry_lines_come_first_by_verb_in_the_order_they_happened() {
        let mut log = log(OperationKind::Copy, &["docs"]);
        for (name, fate) in [
            ("r1", EntryFate::Replaced),
            ("docs/n1", EntryFate::Renamed(OsString::from("n1 (2)"))),
            ("n2", EntryFate::Renamed(OsString::from("n2 (2)"))),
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
                "Renamed docs/n1 \u{2192} docs/n1 (2) from /s to /d",
                "Renamed n2 \u{2192} n2 (2) from /s to /d",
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
    }

    #[test]
    fn a_failed_compression_names_the_source_it_could_not_read_or_else_all() {
        let compress = |written: Option<&str>| {
            let mut log = log(OperationKind::Compress, &["a", "b"]);
            log.set_output(PathBuf::from("/d/out.zip"));
            if let Some(path) = written {
                log.record(&OperationEvent::Output {
                    path: PathBuf::from(path),
                    replace: true,
                });
            }
            log
        };
        let output = Outcome::Failed {
            on: FailedOn::Whole,
            at_destination: true,
            error: IoError::new("full"),
        };
        let source = Outcome::Failed {
            on: FailedOn::Entry {
                item: 0,
                path: PathBuf::from("a"),
                dest: PathBuf::from("/d/out (2).zip"),
            },
            at_destination: false,
            error: IoError::new("denied"),
        };

        assert_eq!(
            compress(Some("/d/out (2).zip")).lines(&output),
            ["Cannot compress 2 items (a, b) from /s to /d/out (2).zip: full at the destination"]
        );
        assert_eq!(
            compress(None).lines(&output),
            ["Cannot compress 2 items (a, b) from /s to /d/out.zip: full at the destination"]
        );
        assert_eq!(
            compress(Some("/d/out (2).zip")).lines(&source),
            ["Cannot compress a from /s to /d/out (2).zip: denied"]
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
    fn a_temporary_extraction_that_fails_names_the_command_and_what_it_was_run_on() {
        let failed = |on, at_destination| Outcome::Failed {
            on,
            at_destination,
            error: IoError::new("full"),
        };
        let entry = |path: &str| FailedOn::Entry {
            item: 0,
            path: PathBuf::from(path),
            dest: PathBuf::from("/tmp/w"),
        };
        let edit = temp(TempUse::Edit, &["b.txt"]);
        let one = temp(TempUse::Start("$term".to_owned()), &["b.txt"]);
        let two = temp(TempUse::Start("$term".to_owned()), &["b.txt", "c.txt"]);

        assert_eq!(
            edit.lines(&failed(entry("b.txt"), true)),
            ["Cannot edit a.zip:/dir/b.txt: full in the temporary directory"]
        );
        assert_eq!(
            one.lines(&failed(entry("b.txt"), true)),
            ["Cannot start $term on b.txt in a.zip:/dir: full in the temporary directory"]
        );
        assert_eq!(
            one.lines(&failed(entry("b.txt/x.txt"), true)),
            [
                "Cannot start $term on b.txt in a.zip:/dir: b.txt/x.txt: full in the temporary directory"
            ]
        );
        assert_eq!(
            two.lines(&failed(entry("b.txt"), true)),
            [
                "Cannot start $term on 2 items (b.txt, c.txt) in a.zip:/dir: b.txt: full in the temporary directory"
            ]
        );
        assert_eq!(
            two.lines(&failed(FailedOn::Item(1), false)),
            ["Cannot start $term on 2 items (b.txt, c.txt) in a.zip:/dir: c.txt: full"]
        );
        assert_eq!(
            two.lines(&failed(FailedOn::Whole, false)),
            ["Cannot start $term on 2 items (b.txt, c.txt) in a.zip:/dir: full"]
        );
    }

    #[test]
    fn a_temporary_extraction_lists_what_it_skipped_before_saying_it_did_not_start() {
        let mut edit = temp(TempUse::Edit, &["c.txt"]);
        for n in 0..11 {
            edit.record(&entry(
                &format!("x{n}"),
                "/tmp/w",
                EntryFate::Unwritable(IoError::new("unsafe")),
            ));
        }
        let two = temp(TempUse::Start("$term".to_owned()), &["b.txt", "c.txt"]);

        let lines = edit.lines(&Outcome::Completed { skipped: 11 });
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[0], "Skipped a.zip:/dir/x0: unsafe");
        assert_eq!(lines[9], "Skipped a.zip:/dir/x9: unsafe");
        assert_eq!(lines[10], "Skipped 1 more entry in a.zip:/dir");
        assert_eq!(
            lines[11],
            "Cannot edit a.zip:/dir/c.txt: 11 entries were skipped"
        );
        assert_eq!(
            two.lines(&Outcome::Completed { skipped: 1 }),
            ["Cannot start $term on 2 items (b.txt, c.txt) in a.zip:/dir: 1 entry was skipped"]
        );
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

    fn temp(usage: TempUse, names: &[&str]) -> OperationLog {
        let from = Location::archive_root(PathBuf::from("/s/a.zip"), Some(ArchiveFormat::Zip))
            .child("dir");
        let mut log = OperationLog::new(
            OperationKind::ExtractToTemp,
            from,
            None,
            names.iter().map(|&name| name.to_owned()).collect(),
        );
        log.set_temp(usage);
        log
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

    fn failed_entry(item: usize, path: &Path, at_destination: bool) -> Outcome {
        Outcome::Failed {
            on: FailedOn::Entry {
                item,
                path: path.to_path_buf(),
                dest: PathBuf::from("/d"),
            },
            at_destination,
            error: IoError::new("denied"),
        }
    }

    fn completed() -> Outcome {
        Outcome::Completed { skipped: 0 }
    }
}
