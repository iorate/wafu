use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use wafu_core::{
    EntryFate, FailedOn, IoError, OperationEvent, OperationKind, OperationSpec, Outcome, Reply,
    Sources,
};

use crate::archive::NestedArchives;
use crate::fs_ops::is_same_file;
use crate::trash::trash;

mod archives;
mod find;
mod rename;

const CHUNK_SIZE: usize = 64 * 1024;
#[cfg(windows)]
const LISTING_SIZE: usize = 64 * 1024;
#[cfg(windows)]
const NAME_AT: usize = std::mem::offset_of!(
    windows::Win32::Storage::FileSystem::FILE_ID_BOTH_DIR_INFO,
    FileName
);
// Special files (FIFOs, sockets, devices) are refused here rather than by the
// core, which does not see the ones inside a directory.
const NOT_REGULAR: &str = "not a regular file";
const IS_DIRECTORY: &str = "the destination exists and is a directory";
const NOT_DIRECTORY: &str = "the destination exists and is not a directory";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const REPLACEMENT_PREFIX: &str = ".wafu-";

// `owner_window` is the raw handle of the window that owns the dialogs the OS
// may show (on Windows, the warning that an item cannot go to the trash).
pub(crate) fn run_operation(
    spec: &OperationSpec,
    owner_window: Option<isize>,
    nested: &NestedArchives,
    replies: &Receiver<Reply>,
    report: &dyn Fn(OperationEvent),
) {
    let mut worker = Worker::new(owner_window, nested, replies, report);
    let outcome = worker.run(spec);
    report(OperationEvent::Finished(outcome));
}

struct Worker<'a> {
    owner_window: Option<isize>,
    nested: &'a NestedArchives,
    replies: &'a Receiver<Reply>,
    report: &'a dyn Fn(OperationEvent),
    // "Apply to all" from an earlier conflict.
    policy: Option<Policy>,
    done: usize,
    last_progress: Option<Instant>,
    // The source being worked on and the directory it is in, which the
    // paths reported for the entries under it start from.
    item: usize,
    base: PathBuf,
    dest: PathBuf,
    // The entries handled other than by making a directory, so that a
    // source left partway can be told from one left untouched.
    changed: usize,
}

impl<'a> Worker<'a> {
    fn new(
        owner_window: Option<isize>,
        nested: &'a NestedArchives,
        replies: &'a Receiver<Reply>,
        report: &'a dyn Fn(OperationEvent),
    ) -> Self {
        Self {
            owner_window,
            nested,
            replies,
            report,
            policy: None,
            done: 0,
            last_progress: None,
            item: 0,
            base: PathBuf::new(),
            dest: PathBuf::new(),
            changed: 0,
        }
    }
}

impl Worker<'_> {
    fn run(&mut self, spec: &OperationSpec) -> Outcome {
        self.dest = spec.dest.clone().unwrap_or_default();
        match &spec.sources {
            Sources::Paths(paths) => match spec.kind {
                OperationKind::CalculateSize => return self.calculate_size(paths, false),
                OperationKind::CalculateSizeOnDisk => return self.calculate_size(paths, true),
                _ => {}
            },
            Sources::Find(query) => return self.find(query),
            Sources::Entries(_) | Sources::Renames(_) => {}
        }
        match self.run_all(spec) {
            Ok(()) => Outcome::Completed,
            Err(Stop::Cancelled) => Outcome::Cancelled,
            Err(Stop::Failed(failure) | Stop::Entry(failure)) => Outcome::Failed {
                on: failure.on.unwrap_or(FailedOn::Whole),
                at_destination: failure.at_destination,
                error: IoError::new(failure.error.to_string()),
            },
        }
    }

    fn run_all(&mut self, spec: &OperationSpec) -> Result<(), Stop> {
        match (&spec.sources, spec.kind) {
            (Sources::Paths(paths), OperationKind::Extract { into_dir }) => {
                self.extract_archives(paths, spec, into_dir)
            }
            (Sources::Paths(paths), OperationKind::Compress) => self.compress(paths, spec),
            (Sources::Paths(paths), kind) => self.run_paths(paths, kind, spec),
            (Sources::Entries(entries), OperationKind::ExtractToTemp) => {
                self.extract_to_temp(entries)
            }
            (Sources::Entries(entries), OperationKind::Extract { into_dir }) => {
                self.extract_nested_archives(entries, spec, into_dir)
            }
            (Sources::Renames(renames), OperationKind::Rename) => self.rename_all(renames),
            (Sources::Find(query), _) => Err(failure(&query.dir, "unsupported operation")),
            (Sources::Renames(renames), _) => Err(failure(&renames.dir, "unsupported operation")),
            (Sources::Entries(entries), _) => {
                let dest = spec
                    .dest
                    .as_deref()
                    .ok_or_else(|| failure(&entries.archive, "no destination"))?;
                self.extract_entries(entries, dest, false)
            }
        }
    }

    fn run_paths(
        &mut self,
        paths: &[PathBuf],
        kind: OperationKind,
        spec: &OperationSpec,
    ) -> Result<(), Stop> {
        for (index, source) in paths.iter().enumerate() {
            self.item = index;
            self.base = source.parent().map(Path::to_path_buf).unwrap_or_default();
            let changed = self.changed;
            let step = match kind {
                OperationKind::Copy => Self::destination(spec, source)
                    .and_then(|dest| self.transfer_item(source, &dest, Transfer::Copy)),
                OperationKind::Move => Self::destination(spec, source)
                    .and_then(|dest| self.move_item(source, &dest, false)),
                OperationKind::Delete => self.delete_item(source),
                OperationKind::Trash => self.trash_item(source),
                OperationKind::Extract { .. }
                | OperationKind::Compress
                | OperationKind::ExtractToTemp
                | OperationKind::CalculateSize
                | OperationKind::CalculateSizeOnDisk
                | OperationKind::Find
                | OperationKind::Rename => {
                    return Err(failure(source, "unsupported operation"));
                }
            };
            self.item_left(index, step.as_ref().ok().copied(), changed);
            step.map_err(|stop| {
                stop.on(|failure| FailedOn::Entry {
                    item: index,
                    path: self.relative(&failure.path),
                    dest: self.dest.clone(),
                })
            })?;
        }
        Ok(())
    }

    // `complete` is `None` when the operation stopped in the item.
    fn item_left(&self, index: usize, complete: Option<bool>, changed: usize) {
        let changed = self.changed > changed;
        let event = match complete {
            Some(true) => OperationEvent::ItemDone { index },
            Some(false) if changed => OperationEvent::ItemPartly { index },
            None if changed => OperationEvent::ItemStopped { index },
            _ => return,
        };
        (self.report)(event);
    }

    fn report_entry(&self, item: usize, path: PathBuf, dest: &Path, fate: EntryFate) {
        (self.report)(OperationEvent::Entry {
            item,
            path,
            dest: dest.to_path_buf(),
            fate,
        });
    }

    fn report_written(&self, item: usize, path: PathBuf, dest: &Path, written: &Destination) {
        let fate = if written.renamed {
            EntryFate::Renamed(written.path.file_name().unwrap_or_default().to_owned())
        } else if written.replace {
            EntryFate::Replaced
        } else {
            return;
        };
        self.report_entry(item, path, dest, fate);
    }

    fn report_skipped(&self, src: &Path) {
        self.report_entry(
            self.item,
            self.relative(src),
            &self.dest,
            EntryFate::Skipped,
        );
    }

    fn report_settled(&self, src: &Path, written: &Destination) {
        self.report_written(self.item, self.relative(src), &self.dest, written);
    }

    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.base).unwrap_or(path).to_path_buf()
    }

    fn destination(spec: &OperationSpec, source: &Path) -> Result<PathBuf, Stop> {
        let dest = spec
            .dest
            .as_deref()
            .ok_or_else(|| failure(source, "no destination"))?;
        let name = source
            .file_name()
            .ok_or_else(|| failure(source, "the path has no name"))?;
        Ok(dest.join(name))
    }

    fn transfer_item(&mut self, src: &Path, dst: &Path, transfer: Transfer) -> Step {
        self.begin(src)?;
        let meta = fs::symlink_metadata(src).map_err(fail(src))?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            self.transfer_link(src, dst, transfer)
        } else if file_type.is_dir() {
            self.transfer_dir(src, dst, &meta, transfer)
        } else if file_type.is_file() {
            self.transfer_file(src, dst, &meta, transfer)
        } else {
            Err(failure(src, NOT_REGULAR))
        }
    }

    fn transfer_dir(
        &mut self,
        src: &Path,
        dst: &Path,
        meta: &Metadata,
        transfer: Transfer,
    ) -> Step {
        if is_within(dst, src) {
            return Err(failure(src, "the destination is inside the source"));
        }
        match fs::symlink_metadata(dst) {
            Ok(existing) if existing.is_dir() => {}
            Ok(_) => {
                return Err(failure(src, NOT_DIRECTORY));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(dst).map_err(fail_dest(src))?;
            }
            Err(error) => {
                return Err(fail_dest(src)(error));
            }
        }
        let mut complete = true;
        for child in children(src)? {
            let name = child.file_name().unwrap_or_default();
            complete &= self.transfer_item(&child, &dst.join(name), transfer)?;
        }
        // Writing the children moved the directory's time, so it is set last.
        copy_metadata(dst, meta);
        if transfer == Transfer::MoveByCopy && complete {
            remove_dir(src).map_err(fail(src))?;
        }
        self.done += 1;
        Ok(complete)
    }

    fn transfer_file(
        &mut self,
        src: &Path,
        dst: &Path,
        meta: &Metadata,
        transfer: Transfer,
    ) -> Step {
        let Some(dst) = self.clear_destination(src, dst, Some(src), &[])? else {
            self.report_skipped(src);
            return Ok(false);
        };
        self.copy_file(src, &dst, meta, transfer)
    }

    fn copy_file(
        &mut self,
        src: &Path,
        dst: &Destination,
        meta: &Metadata,
        transfer: Transfer,
    ) -> Step {
        write_replacing(dst, src, |path| {
            self.write_file(src, path)?;
            copy_metadata(path, meta);
            Ok(())
        })?;
        self.changed += 1;
        self.report_settled(src, dst);
        if transfer == Transfer::MoveByCopy {
            remove_file(src).map_err(fail(src))?;
        }
        self.done += 1;
        Ok(true)
    }

    fn transfer_link(&mut self, src: &Path, dst: &Path, transfer: Transfer) -> Step {
        let target = fs::read_link(src).map_err(fail(src))?;
        let Some(dst) = self.clear_destination(src, dst, Some(src), &[])? else {
            self.report_skipped(src);
            return Ok(false);
        };
        self.copy_link(src, &target, &dst, transfer)
    }

    fn copy_link(
        &mut self,
        src: &Path,
        target: &Path,
        dst: &Destination,
        transfer: Transfer,
    ) -> Step {
        if dst.replace {
            let temp = temp_beside(&dst.path, |path| make_symlink(target, src, path))
                .map_err(fail_dest(src))?;
            if let Err(error) = replace(&temp, &dst.path) {
                let _ = remove_file(&temp);
                return Err(fail_dest(src)(error));
            }
        } else {
            make_symlink(target, src, &dst.path).map_err(fail_dest(src))?;
        }
        self.changed += 1;
        self.report_settled(src, dst);
        if transfer == Transfer::MoveByCopy {
            remove_file(src).map_err(fail(src))?;
        }
        self.done += 1;
        Ok(true)
    }

    // Decides where a file or link for `dst` goes, asking about a conflict.
    // Returns that path, which may have been renamed, with whether the entry
    // there is to be replaced, or `None` to skip. An archive entry passes no
    // `on_disk`: it is not a file on disk, so the same-file check could only
    // fail. A compression passes its sources as
    // `keep` instead: its output is a copy of none of them, and a rename in the
    // conflict or another spelling of the name can still land it on any of them.
    fn clear_destination(
        &mut self,
        src: &Path,
        dst: &Path,
        on_disk: Option<&Path>,
        keep: &[PathBuf],
    ) -> Result<Option<Destination>, Stop> {
        let mut dst = dst.to_path_buf();
        let mut renamed = false;
        loop {
            let existing = match fs::symlink_metadata(&dst) {
                Ok(existing) => existing,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Some(Destination {
                        path: dst,
                        replace: false,
                        renamed,
                    }));
                }
                Err(error) => {
                    return Err(fail_dest(src)(error));
                }
            };
            if existing.is_dir() {
                return Err(refuse(src, IS_DIRECTORY));
            }
            match self.resolve_conflict(src, &dst)? {
                Resolution::Overwrite => {
                    // A destination that cannot be told apart from the source is
                    // not replaced.
                    if let Some(on_disk) = on_disk
                        && is_same_file(on_disk, &dst).map_err(fail(src))?
                    {
                        return Err(failure(src, "the destination is the same file"));
                    }
                    for kept in keep {
                        if is_same_file(kept, &dst).map_err(fail(kept))? {
                            return Err(failure(&dst, "the output is inside the source"));
                        }
                    }
                    return Ok(Some(Destination {
                        path: dst,
                        replace: true,
                        renamed,
                    }));
                }
                Resolution::Skip => return Ok(None),
                Resolution::Rename(name) => {
                    let parent = dst.parent().map(Path::to_path_buf).unwrap_or_default();
                    dst = parent.join(name);
                    renamed = true;
                }
            }
        }
    }

    fn resolve_conflict(&mut self, src: &Path, dst: &Path) -> Result<Resolution, Stop> {
        match self.policy {
            Some(Policy::Overwrite) => return Ok(Resolution::Overwrite),
            Some(Policy::Skip) => return Ok(Resolution::Skip),
            None => {}
        }
        (self.report)(OperationEvent::Conflict {
            source: src.to_path_buf(),
            dest: dst.to_path_buf(),
        });
        loop {
            match self.replies.recv() {
                Ok(Reply::Overwrite { all }) => {
                    if all {
                        self.policy = Some(Policy::Overwrite);
                    }
                    return Ok(Resolution::Overwrite);
                }
                Ok(Reply::Skip { all }) => {
                    if all {
                        self.policy = Some(Policy::Skip);
                    }
                    return Ok(Resolution::Skip);
                }
                Ok(Reply::Rename(name)) => return Ok(Resolution::Rename(name)),
                Ok(Reply::Cancel) | Err(_) => return Err(Stop::Cancelled),
                // Not an answer to this question.
                Ok(Reply::Password(_)) => {}
            }
        }
    }

    // Copies the contents in chunks, checking for a cancellation between them.
    fn write_file(&mut self, src: &Path, dst: &Path) -> Result<(), Stop> {
        let mut reader = File::open(src).map_err(fail(src))?;
        let mut writer = File::create(dst).map_err(fail_dest(src))?;
        let mut buffer = vec![0; CHUNK_SIZE];
        loop {
            self.check_cancel()?;
            let read = reader.read(&mut buffer).map_err(fail(src))?;
            if read == 0 {
                break;
            }
            writer.write_all(&buffer[..read]).map_err(fail_dest(src))?;
        }
        writer.flush().map_err(fail_dest(src))?;
        Ok(())
    }

    // `renamed` means `dst` is the name a conflict was answered with.
    fn move_item(&mut self, src: &Path, dst: &Path, renamed: bool) -> Step {
        self.begin(src)?;
        let meta = fs::symlink_metadata(src).map_err(fail(src))?;
        if meta.is_dir() && is_within(dst, src) {
            return Err(failure(src, "the destination is inside the source"));
        }
        let existing = match fs::symlink_metadata(dst) {
            Ok(existing) => existing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let dst = Destination {
                    path: dst.to_path_buf(),
                    replace: false,
                    renamed,
                };
                return self.move_to(src, &dst, &meta);
            }
            Err(error) => {
                return Err(fail_dest(src)(error));
            }
        };
        if meta.is_dir() && existing.is_dir() {
            let mut complete = true;
            for child in children(src)? {
                let name = child.file_name().unwrap_or_default();
                complete &= self.move_item(&child, &dst.join(name), false)?;
            }
            if complete {
                remove_dir(src).map_err(fail(src))?;
            }
            self.done += 1;
            return Ok(complete);
        }
        if existing.is_dir() {
            return Err(failure(src, IS_DIRECTORY));
        }
        if meta.is_dir() {
            return Err(failure(src, NOT_DIRECTORY));
        }
        match self.resolve_conflict(src, dst)? {
            Resolution::Overwrite => {
                // A destination that cannot be told apart from the source is
                // not replaced.
                if is_same_file(src, dst).map_err(fail(src))? {
                    return Err(failure(src, "the destination is the same file"));
                }
                let dst = Destination {
                    path: dst.to_path_buf(),
                    replace: true,
                    renamed,
                };
                self.move_to(src, &dst, &meta)
            }
            Resolution::Skip => {
                self.report_skipped(src);
                Ok(false)
            }
            Resolution::Rename(name) => {
                let parent = dst.parent().map(Path::to_path_buf).unwrap_or_default();
                self.move_item(src, &parent.join(name), true)
            }
        }
    }

    // A rename when the file system allows it; copying and removing when it
    // crosses devices. A file or link it replaces is not asked about again.
    fn move_to(&mut self, src: &Path, dst: &Destination, meta: &Metadata) -> Step {
        let renamed = if dst.replace {
            replace(src, &dst.path)
        } else {
            fs::rename(src, &dst.path)
        };
        match renamed {
            Ok(()) => {
                self.done += 1;
                self.changed += 1;
                self.report_settled(src, dst);
                Ok(true)
            }
            // One renamed in a conflict is copied here rather than through
            // `transfer_item`, which would not report the new name.
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                if !dst.replace && !dst.renamed {
                    self.transfer_item(src, &dst.path, Transfer::MoveByCopy)
                } else if meta.is_symlink() {
                    let target = fs::read_link(src).map_err(fail(src))?;
                    self.copy_link(src, &target, dst, Transfer::MoveByCopy)
                } else if meta.is_file() {
                    self.copy_file(src, dst, meta, Transfer::MoveByCopy)
                } else {
                    Err(failure(src, NOT_REGULAR))
                }
            }
            Err(error) => Err(fail(src)(error)),
        }
    }

    fn delete_item(&mut self, path: &Path) -> Step {
        self.begin(path)?;
        let meta = fs::symlink_metadata(path).map_err(fail(path))?;
        if meta.is_symlink() {
            remove_file(path).map_err(fail(path))?;
        } else if meta.is_dir() {
            for child in children(path)? {
                self.delete_item(&child)?;
            }
            remove_dir(path).map_err(fail(path))?;
        } else {
            remove_file(path).map_err(fail(path))?;
        }
        self.done += 1;
        self.changed += 1;
        Ok(true)
    }

    fn trash_item(&mut self, path: &Path) -> Step {
        self.begin(path)?;
        trash(path, self.owner_window).map_err(fail(path))?;
        self.done += 1;
        Ok(true)
    }

    fn calculate_size(&mut self, paths: &[PathBuf], on_disk: bool) -> Outcome {
        let mut total = SizeTotal::default();
        for path in paths {
            if self
                .measure(path, target_size(path, on_disk), on_disk, &mut total)
                .is_err()
            {
                return Outcome::Cancelled;
            }
        }
        Outcome::Measured {
            files: total.files,
            directories: total.directories,
            bytes: total.bytes,
        }
    }

    // Unlike the other operations, an entry that cannot be read is reported
    // and passed over, since a total with a few entries left out is still
    // worth having. Only a cancellation stops the walk.
    fn measure(
        &mut self,
        path: &Path,
        size: io::Result<EntrySize>,
        on_disk: bool,
        total: &mut SizeTotal,
    ) -> Result<(), Stop> {
        self.begin(path)?;
        let size = match size {
            Ok(size) => size,
            Err(error) => {
                self.report_unreadable(path, &error);
                return Ok(());
            }
        };
        if size.link {
            return Ok(());
        }
        if !size.dir {
            self.done += 1;
            total.files += 1;
            let bytes = if !on_disk {
                size.len
            } else if size
                .hard_link
                .is_some_and(|id| !total.hard_links.insert(id))
            {
                0
            } else {
                size.allocated
            };
            total.bytes = total.bytes.saturating_add(bytes);
            return Ok(());
        }
        // Collected before going down, so that a deep tree holds one
        // directory open at a time instead of one per level.
        let entries = match sizes_in(path) {
            Ok(entries) => entries,
            Err(error) => {
                self.report_unreadable(path, &error);
                return Ok(());
            }
        };
        self.done += 1;
        total.directories += 1;
        for entry in entries {
            match entry {
                Ok((path, size)) => self.measure(&path, size, on_disk, total)?,
                // The entry has no name to report, so its directory stands
                // for it.
                Err(error) => self.report_unreadable(path, &error),
            }
        }
        Ok(())
    }

    fn report_unreadable(&self, path: &Path, error: &io::Error) {
        (self.report)(OperationEvent::Unreadable {
            path: path.to_path_buf(),
            error: IoError::new(error.to_string()),
        });
    }

    // The start of every item: a chance to stop, and a progress report.
    fn begin(&mut self, path: &Path) -> Result<(), Stop> {
        self.check_cancel()?;
        self.report_progress(path);
        Ok(())
    }

    fn report_progress(&mut self, path: &Path) {
        let now = Instant::now();
        let due = self
            .last_progress
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
        if due {
            self.last_progress = Some(now);
            (self.report)(OperationEvent::Progress {
                current: path.to_path_buf(),
                done: self.done,
            });
        }
    }

    fn check_cancel(&self) -> Result<(), Stop> {
        match self.replies.try_recv() {
            Ok(Reply::Cancel) | Err(TryRecvError::Disconnected) => Err(Stop::Cancelled),
            Ok(_) | Err(TryRecvError::Empty) => Ok(()),
        }
    }
}

#[derive(Default)]
struct SizeTotal {
    files: usize,
    directories: usize,
    bytes: u64,
    hard_links: HashSet<(u64, u64)>,
}

// A directory's own sizes are not added.
struct EntrySize {
    link: bool,
    dir: bool,
    len: u64,
    allocated: u64,
    // The device and inode of a file with more than one hard link, so that
    // the space it takes up is added once however many names it has.
    hard_link: Option<(u64, u64)>,
}

type Child = io::Result<(PathBuf, io::Result<EntrySize>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    Overwrite,
    Skip,
}

// Why an operation stops early.
enum Stop {
    Cancelled,
    Failed(Failure),
    // Only this item cannot be written. Extraction skips it and goes on;
    // everything else stops as on `Failed`.
    Entry(Failure),
}

struct Failure {
    // The source, or the entry of an archive as shown, being worked on.
    path: PathBuf,
    error: io::Error,
    at_destination: bool,
    // What the core is told failed, set by the step that knows.
    on: Option<FailedOn>,
}

impl Failure {
    fn new(path: &Path, error: io::Error, at_destination: bool) -> Self {
        Self {
            path: path.to_path_buf(),
            error,
            at_destination,
            on: None,
        }
    }
}

impl Stop {
    // For a step whose failure concerns more than one entry.
    fn fatal(self) -> Self {
        match self {
            Self::Entry(failure) => Self::Failed(failure),
            stop => stop,
        }
    }

    // Says what failed, unless a step further in has said it.
    fn on(self, on: impl FnOnce(&Failure) -> FailedOn) -> Self {
        let locate = |mut failure: Failure| {
            if failure.on.is_none() {
                failure.on = Some(on(&failure));
            }
            failure
        };
        match self {
            Self::Cancelled => Self::Cancelled,
            Self::Failed(failure) => Self::Failed(locate(failure)),
            Self::Entry(failure) => Self::Entry(locate(failure)),
        }
    }
}

// Whether an item is copied as is, or copied because it cannot be renamed
// across devices and its source is removed afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Copy,
    MoveByCopy,
}

struct Destination {
    path: PathBuf,
    replace: bool,
    renamed: bool,
}

enum Resolution {
    Overwrite,
    Skip,
    Rename(OsString),
}

// `Ok(true)` means the item was handled with nothing skipped under it.
type Step = Result<bool, Stop>;

// The entries of a directory in name order, so that progress is predictable.
fn children(dir: &Path) -> Result<Vec<PathBuf>, Stop> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(fail(dir))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<_>>()
        .map_err(fail(dir))?;
    paths.sort();
    Ok(paths)
}

fn is_within(path: &Path, base: &Path) -> bool {
    path.starts_with(base)
        || real_path(path)
            .zip(real_path(base))
            .is_some_and(|(path, base)| path.starts_with(base))
}

fn real_path(path: &Path) -> Option<PathBuf> {
    let parent = fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

// Best effort: a file that could not take its time or mode is still copied.
// The time is set here because `fs::copy` does not promise to keep it.
fn copy_metadata(dst: &Path, meta: &Metadata) {
    if let Ok(modified) = meta.modified()
        && let Ok(file) = open_for_times(dst)
    {
        let _ = file.set_times(FileTimes::new().set_modified(modified));
    }
    let _ = fs::set_permissions(dst, meta.permissions());
}

#[cfg(unix)]
fn open_for_times(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
fn open_for_times(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    // Directories can only be opened with backup semantics.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(unix)]
fn target_size(path: &Path, _on_disk: bool) -> io::Result<EntrySize> {
    fs::symlink_metadata(path).map(|meta| entry_size(&meta))
}

// The metadata of an entry does not follow a link.
#[cfg(unix)]
fn sizes_in(dir: &Path) -> io::Result<Vec<Child>> {
    Ok(fs::read_dir(dir)?
        .map(|entry| {
            entry.map(|entry| {
                let size = entry.metadata().map(|meta| entry_size(&meta));
                (entry.path(), size)
            })
        })
        .collect())
}

#[cfg(unix)]
fn entry_size(meta: &Metadata) -> EntrySize {
    use std::os::unix::fs::MetadataExt;

    // `st_blocks` counts 512-byte units on Linux and macOS alike, whatever
    // the block size of the file system.
    const BLOCK: u64 = 512;

    EntrySize {
        link: meta.is_symlink(),
        dir: meta.is_dir(),
        len: meta.len(),
        allocated: meta.blocks().saturating_mul(BLOCK),
        hard_link: (meta.is_file() && meta.nlink() > 1).then(|| (meta.dev(), meta.ino())),
    }
}

#[cfg(windows)]
fn target_size(path: &Path, on_disk: bool) -> io::Result<EntrySize> {
    let meta = fs::symlink_metadata(path)?;
    let (link, dir) = (meta.is_symlink(), meta.is_dir());
    let allocated = if on_disk && !link && !dir {
        // A file that cannot be opened even for its attributes (one in use
        // by the system, such as the page file) still shows in the listing of
        // its directory, as it does when the directory is what is measured.
        allocation_size(path).or_else(|error| listed_allocation(path).ok_or(error))?
    } else {
        0
    };
    Ok(EntrySize {
        link,
        dir,
        len: meta.len(),
        allocated,
        hard_link: None,
    })
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn allocation_size(path: &Path) -> io::Result<u64> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
    };

    // Opened for its attributes only and without following a reparse point,
    // so that the file is not read and a cloud file is not downloaded.
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let mut info = FILE_STANDARD_INFO::default();
    // The struct is a few dozen bytes.
    #[allow(clippy::cast_possible_truncation)]
    let length = std::mem::size_of::<FILE_STANDARD_INFO>() as u32;
    // SAFETY: the handle stays open for the call, and `info` is writable and
    // as large as the length passed.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileStandardInfo,
            (&raw mut info).cast(),
            length,
        )
    }?;
    Ok(u64::try_from(info.AllocationSize).unwrap_or(0))
}

#[cfg(windows)]
fn listed_allocation(path: &Path) -> Option<u64> {
    sizes_in(path.parent()?)
        .ok()?
        .into_iter()
        .flatten()
        .find(|(listed, _)| listed.file_name() == path.file_name())
        .and_then(|(_, size)| size.ok())
        .map(|size| size.allocated)
}

// The listing gives the type and sizes of every child without opening it,
// which keeps a large tree fast and leaves cloud files where they are.
#[cfg(windows)]
#[allow(unsafe_code)]
fn sizes_in(dir: &Path) -> io::Result<Vec<Child>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FileIdBothDirectoryInfo,
        GetFileInformationByHandleEx,
    };

    let handle = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(dir)?;
    // Words, for the 8-byte alignment the entries require. They are copied
    // out as bytes, so that the fields are read without casting pointers.
    let mut words = vec![0u64; LISTING_SIZE / 8];
    let mut bytes = Vec::with_capacity(LISTING_SIZE);
    // 64 KiB fits in a `u32`.
    #[allow(clippy::cast_possible_truncation)]
    let length = LISTING_SIZE as u32;
    let mut entries = Vec::new();
    let mut first = true;
    loop {
        // SAFETY: the handle stays open for the call, and `words` is writable,
        // 8-byte aligned, and as large as the length passed.
        let listed = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(handle.as_raw_handle()),
                FileIdBothDirectoryInfo,
                words.as_mut_ptr().cast(),
                length,
            )
        };
        match listed {
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            // The first call fails this way when there is no entry at all,
            // which happens in an empty drive root, as it has no `.` and `..`.
            Err(error) if first && error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => break,
            Err(error) if first => return Err(error.into()),
            Err(error) => {
                entries.push(Err(error.into()));
                break;
            }
            Ok(()) => {}
        }
        first = false;
        bytes.clear();
        bytes.extend(words.iter().flat_map(|word| word.to_ne_bytes()));
        if read_listing(&bytes, dir, &mut entries).is_none() {
            entries.push(Err(io::Error::other("malformed directory listing")));
            break;
        }
    }
    Ok(entries)
}

// Adds the entries of one batch, or returns `None` when the batch does not
// hold together.
#[cfg(windows)]
fn read_listing(bytes: &[u8], dir: &Path, entries: &mut Vec<Child>) -> Option<()> {
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStringExt;

    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO as Info,
    };

    // With the reparse point attribute set, `EaSize` holds the reparse tag.
    // As in std's `is_symlink`, only a name surrogate (a symbolic link or a
    // junction) is a link; a cloud file or a deduplicated file is not.
    const NAME_SURROGATE: u32 = 0x2000_0000;

    let mut offset: usize = 0;
    loop {
        let header = bytes.get(offset..offset.checked_add(NAME_AT)?)?;
        let u32_at = |at: usize| u32::from_ne_bytes(header[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| {
            u64::try_from(i64::from_ne_bytes(header[at..at + 8].try_into().unwrap())).unwrap_or(0)
        };
        let name_length = usize::try_from(u32_at(offset_of!(Info, FileNameLength))).ok()?;
        let name = bytes.get(offset + NAME_AT..(offset + NAME_AT).checked_add(name_length)?)?;
        let name: Vec<u16> = name
            .as_chunks()
            .0
            .iter()
            .map(|&pair| u16::from_ne_bytes(pair))
            .collect();
        let name = OsString::from_wide(&name);
        if name != "." && name != ".." {
            let attributes = u32_at(offset_of!(Info, FileAttributes));
            let link = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && u32_at(offset_of!(Info, EaSize)) & NAME_SURROGATE != 0;
            let size = EntrySize {
                link,
                dir: !link && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                len: u64_at(offset_of!(Info, EndOfFile)),
                allocated: u64_at(offset_of!(Info, AllocationSize)),
                // Hard links are not told apart: a file with several names
                // adds its space under each, as in Explorer's "Size on disk".
                hard_link: None,
            };
            entries.push(Ok((dir.join(name), Ok(size))));
        }
        let next = usize::try_from(u32_at(offset_of!(Info, NextEntryOffset))).ok()?;
        if next == 0 {
            return Some(());
        }
        offset = offset.checked_add(next)?;
    }
}

#[cfg(unix)]
fn make_symlink(target: &Path, _src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, dst)
}

#[cfg(windows)]
fn make_symlink(target: &Path, src: &Path, dst: &Path) -> io::Result<()> {
    // The kind of link is fixed on Windows; a broken link becomes a file link.
    if fs::metadata(src).is_ok_and(|meta| meta.is_dir()) {
        std::os::windows::fs::symlink_dir(target, dst)
    } else {
        std::os::windows::fs::symlink_file(target, dst)
    }
}

// Writes a file at `dst` through `write`. One that replaces another is written
// under a temporary name beside it and put in its place once complete, so that
// a failure or a cancellation leaves the old one. Whatever was written is
// removed when the write does not finish, as a file with the right name and
// partial content could pass for a finished one.
fn write_replacing(
    dst: &Destination,
    shown: &Path,
    write: impl FnOnce(&Path) -> Result<(), Stop>,
) -> Result<(), Stop> {
    let path = if dst.replace {
        temp_beside(&dst.path, |path| File::create_new(path).map(drop)).map_err(fail_dest(shown))?
    } else {
        dst.path.clone()
    };
    let result = write(&path).and_then(|()| {
        if dst.replace {
            replace(&path, &dst.path).map_err(fail_dest(shown))
        } else {
            Ok(())
        }
    });
    if result.is_err() {
        let _ = remove_file(&path);
    }
    result
}

fn temp_beside(dst: &Path, create: impl FnMut(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    let dir = dst.parent().unwrap_or(Path::new(""));
    let mut temp = tempfile::Builder::new()
        .prefix(REPLACEMENT_PREFIX)
        .make_in(dir, create)?
        .into_temp_path();
    temp.disable_cleanup(true);
    Ok(temp.to_path_buf())
}

#[cfg(windows)]
fn replace(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    let is_dir_link = |path: &Path| {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink_dir())
    };
    if !is_dir_link(src) && !is_dir_link(dst) {
        return rename_over_read_only(src, dst);
    }
    // A link to a directory is a directory to the rename, which puts a
    // directory only in the place of another and a file only in the place of a
    // file. The one in the way is moved aside rather than removed, so that it
    // can be put back when the rename fails.
    let aside = temp_beside(dst, |path| {
        // `fs::rename` would replace an entry that took the name already.
        if fs::symlink_metadata(path).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(dst, path)
    })?;
    match fs::rename(src, dst) {
        Ok(()) => {
            let _ = remove_file(&aside);
            Ok(())
        }
        Err(error) => {
            let _ = fs::rename(&aside, dst);
            Err(error)
        }
    }
}

// The read-only attribute is cleared only for the retry, and set again when
// the retry fails too, since the file then stays.
#[cfg(windows)]
fn rename_over_read_only(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let Ok(meta) = fs::symlink_metadata(dst) else {
                return Err(error);
            };
            let read_only = meta.permissions();
            if !read_only.readonly() {
                return Err(error);
            }
            let mut writable = read_only.clone();
            // Only the Windows read-only attribute is touched here.
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            if fs::set_permissions(dst, writable).is_err() {
                return Err(error);
            }
            fs::rename(src, dst).inspect_err(|_| {
                let _ = fs::set_permissions(dst, read_only);
            })
        }
        result => result,
    }
}

#[cfg(not(windows))]
fn replace(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)
}

// Removes a file or a link, clearing the read-only attribute on Windows if
// that is what stands in the way.
fn remove_file(path: &Path) -> io::Result<()> {
    retry_writable(path, remove_file_or_link)
}

fn remove_dir(path: &Path) -> io::Result<()> {
    retry_writable(path, |path| fs::remove_dir(path))
}

#[cfg(windows)]
fn remove_file_or_link(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    // A link to a directory is a directory to the removal functions.
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_file_or_link(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

#[cfg(windows)]
fn retry_writable(path: &Path, remove: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    match remove(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            if let Ok(meta) = fs::symlink_metadata(path) {
                let mut permissions = meta.permissions();
                // Only the Windows read-only attribute is touched here; the
                // entry is about to be removed anyway.
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = fs::set_permissions(path, permissions);
            }
            remove(path)
        }
        result => result,
    }
}

#[cfg(not(windows))]
fn retry_writable(path: &Path, remove: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    remove(path)
}

fn fail(path: &Path) -> impl Fn(io::Error) -> Stop {
    let path = path.to_path_buf();
    move |error| Stop::Failed(Failure::new(&path, error, false))
}

// For writing where the operation puts things, as `fail` is for its sources.
fn fail_dest(path: &Path) -> impl Fn(io::Error) -> Stop {
    let path = path.to_path_buf();
    move |error| Stop::Failed(Failure::new(&path, error, true))
}

fn failure(path: &Path, message: &str) -> Stop {
    Stop::Failed(Failure::new(path, io::Error::other(message), false))
}

fn refuse(path: &Path, message: &str) -> Stop {
    Stop::Entry(Failure::new(path, io::Error::other(message), false))
}

fn refuse_io(path: &Path) -> impl Fn(io::Error) -> Stop {
    let path = path.to_path_buf();
    move |error| Stop::Entry(Failure::new(&path, error, false))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::mpsc::{self, Sender};
    use std::time::SystemTime;

    use tempfile::TempDir;

    use super::*;
    use crate::watch::tests::symlink;

    #[test]
    fn copies_files_and_directories_with_their_times() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(src.join("d").join("e")).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("a"), b"hello").unwrap();
        fs::write(src.join("d").join("b"), b"x").unwrap();
        fs::write(src.join("d").join("e").join("c"), b"").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for path in [src.join("a"), src.join("d").join("b"), src.join("d")] {
            open_for_times(&path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(old))
                .unwrap();
        }

        let (outcome, done, events) = run(&copy(&[src.join("a"), src.join("d")], &dst), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 5);
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"hello");
        assert_eq!(fs::read(dst.join("d").join("b")).unwrap(), b"x");
        assert!(dst.join("d").join("e").join("c").is_file());
        assert_eq!(modified(&dst.join("a")), old);
        assert_eq!(modified(&dst.join("d").join("b")), old);
        assert_eq!(modified(&dst.join("d")), old);
        assert_eq!(
            events[0],
            OperationEvent::Progress {
                current: src.join("a"),
                done: 0
            }
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, OperationEvent::ItemDone { .. }))
                .collect::<Vec<_>>(),
            [
                &OperationEvent::ItemDone { index: 0 },
                &OperationEvent::ItemDone { index: 1 }
            ]
        );
        // The source is untouched.
        assert!(src.join("a").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn copies_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("x"), b"#!/bin/sh").unwrap();
        fs::set_permissions(src.join("x"), fs::Permissions::from_mode(0o755)).unwrap();

        let (outcome, _, _) = run(&copy(&[src.join("x")], &dst), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(
            fs::metadata(dst.join("x")).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn merges_into_an_existing_directory() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(src.join("d")).unwrap();
        fs::create_dir_all(dst.join("d")).unwrap();
        fs::write(src.join("d").join("new"), b"n").unwrap();
        fs::write(dst.join("d").join("old"), b"o").unwrap();

        let (outcome, _, _) = run(&copy(&[src.join("d")], &dst), []);

        assert_eq!(outcome, Outcome::Completed);
        assert!(dst.join("d").join("new").is_file());
        assert!(dst.join("d").join("old").is_file());
    }

    #[test]
    fn a_conflict_is_asked_about_and_overwritten_or_skipped() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a", "b"], &["a", "b"]);

        let (outcome, done, events) = run(
            &copy(&[src.join("a"), src.join("b")], &dst),
            [Reply::Overwrite { all: false }, Reply::Skip { all: false }],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 1);
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"src a");
        assert_eq!(fs::read(dst.join("b")).unwrap(), b"dst b");
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, OperationEvent::Conflict { .. }))
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, OperationEvent::ItemDone { .. }))
                .collect::<Vec<_>>(),
            [&OperationEvent::ItemDone { index: 0 }]
        );
        assert_eq!(
            entry_fates(&events),
            [
                (0, PathBuf::from("a"), EntryFate::Replaced),
                (1, PathBuf::from("b"), EntryFate::Skipped),
            ]
        );
    }

    #[test]
    fn entries_under_a_source_are_reported_from_its_directory() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &[], &[]);
        fs::create_dir_all(src.join("d").join("e")).unwrap();
        fs::create_dir_all(dst.join("d").join("e")).unwrap();
        fs::write(src.join("d").join("e").join("x"), b"src").unwrap();
        fs::write(dst.join("d").join("e").join("x"), b"dst").unwrap();
        fs::write(src.join("d").join("y"), b"src").unwrap();

        let (_, _, events) = run(
            &copy(&[src.join("d")], &dst),
            [Reply::Rename(OsString::from("x2"))],
        );

        assert_eq!(
            entry_fates(&events),
            [(
                0,
                PathBuf::from("d").join("e").join("x"),
                EntryFate::Renamed(OsString::from("x2"))
            )]
        );
        assert!(events.iter().all(|event| match event {
            OperationEvent::Entry { dest, .. } => *dest == dst,
            _ => true,
        }));
        assert!(events.contains(&OperationEvent::ItemDone { index: 0 }));
    }

    #[test]
    fn a_source_is_partly_done_when_some_but_not_all_of_it_is() {
        // A directory copied is made, which alone does not count; one moved
        // is taken from the source, which does.
        for (operation, sub) in [
            (copy as fn(&[PathBuf], &Path) -> OperationSpec, true),
            (mv, false),
        ] {
            let dir = TempDir::new().unwrap();
            let (src, dst) = two_dirs(&dir, &[], &[]);
            for name in ["part", "none"] {
                fs::create_dir_all(src.join(name)).unwrap();
                if sub {
                    fs::create_dir(src.join(name).join("sub")).unwrap();
                }
                fs::create_dir_all(dst.join(name)).unwrap();
                fs::write(src.join(name).join("x"), b"src").unwrap();
                fs::write(dst.join(name).join("x"), b"dst").unwrap();
            }
            fs::write(src.join("part").join("y"), b"src").unwrap();
            let spec = operation(&[src.join("part"), src.join("none")], &dst);

            let (_, _, events) = run(&spec, [Reply::Skip { all: true }]);

            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(
                        event,
                        OperationEvent::ItemDone { .. } | OperationEvent::ItemPartly { .. }
                    ))
                    .collect::<Vec<_>>(),
                [&OperationEvent::ItemPartly { index: 0 }],
                "{:?}",
                spec.kind
            );
        }
    }

    #[test]
    fn a_source_the_operation_stops_in_is_stopped_once_something_under_it_was_handled() {
        // `b` cannot be copied over a directory; `a` is copied before it.
        for (files, stopped) in [(&["a", "b"][..], true), (&["b"][..], false)] {
            let dir = TempDir::new().unwrap();
            let (src, dst) = two_dirs(&dir, &[], &[]);
            fs::create_dir_all(src.join("d")).unwrap();
            for name in files {
                fs::write(src.join("d").join(name), b"src").unwrap();
            }
            fs::create_dir_all(dst.join("d").join("b")).unwrap();

            let (outcome, _, events) = run(&copy(&[src.join("d")], &dst), []);

            assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
            let left: Vec<_> = events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        OperationEvent::ItemDone { .. }
                            | OperationEvent::ItemPartly { .. }
                            | OperationEvent::ItemStopped { .. }
                    )
                })
                .collect();
            if stopped {
                assert_eq!(left, [&OperationEvent::ItemStopped { index: 0 }]);
            } else {
                assert!(left.is_empty(), "{left:?}");
            }
        }
    }

    #[test]
    fn apply_to_all_answers_the_conflicts_that_follow() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a", "b", "c"], &["a", "b", "c"]);

        let (outcome, done, events) = run(
            &copy(&[src.join("a"), src.join("b"), src.join("c")], &dst),
            [Reply::Skip { all: true }],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 0);
        assert_eq!(conflicts(&events), 1);
        assert_eq!(fs::read(dst.join("c")).unwrap(), b"dst c");

        let (outcome, done, events) = run(
            &copy(&[src.join("a"), src.join("b")], &dst),
            [Reply::Overwrite { all: true }],
        );
        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 2);
        assert_eq!(conflicts(&events), 1);
        assert_eq!(fs::read(dst.join("b")).unwrap(), b"src b");
    }

    #[test]
    fn renaming_a_conflict_writes_the_new_name_and_asks_again_when_it_exists() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a"], &["a", "a2"]);

        let (outcome, done, events) = run(
            &copy(&[src.join("a")], &dst),
            [
                Reply::Rename(OsString::from("a2")),
                Reply::Rename(OsString::from("a3")),
            ],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 1);
        assert_eq!(fs::read(dst.join("a3")).unwrap(), b"src a");
        assert_eq!(fs::read(dst.join("a2")).unwrap(), b"dst a2");
        assert_eq!(
            events[2],
            OperationEvent::Conflict {
                source: src.join("a"),
                dest: dst.join("a2"),
            }
        );
    }

    #[test]
    fn aborting_a_conflict_cancels() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a", "b"], &["a"]);

        let (outcome, done, _) = run(
            &copy(&[src.join("a"), src.join("b")], &dst),
            [Reply::Cancel],
        );

        assert_eq!(outcome, Outcome::Cancelled);
        assert_eq!(done, 0);
        assert!(!dst.join("b").exists());
    }

    #[test]
    fn copying_a_file_onto_itself_is_an_error() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a"), b"a").unwrap();

        let (outcome, _, _) = run(
            &copy(&[dir.path().join("a")], dir.path()),
            [Reply::Overwrite { all: false }],
        );

        assert!(matches!(outcome, Outcome::Failed { .. }));
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"a");
    }

    #[test]
    fn copying_over_a_broken_link_replaces_it() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a"], &[]);
        if !symlink(Path::new("nowhere"), &dst.join("a")) {
            return;
        }

        let (outcome, _, _) = run(
            &copy(&[src.join("a")], &dst),
            [Reply::Overwrite { all: false }],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert!(!fs::symlink_metadata(dst.join("a")).unwrap().is_symlink());
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"src a");
    }

    #[test]
    fn a_file_and_a_directory_of_the_same_name_are_an_error() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["x"], &[]);
        fs::create_dir(dst.join("x")).unwrap();

        let (outcome, _, _) = run(&copy(&[src.join("x")], &dst), []);

        let Outcome::Failed {
            on,
            at_destination,
            error,
        } = outcome
        else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(
            on,
            FailedOn::Entry {
                item: 0,
                path: PathBuf::from("x"),
                dest: dst,
            }
        );
        assert!(!at_destination);
        assert_eq!(
            error.to_string(),
            "the destination exists and is a directory"
        );
    }

    #[test]
    fn a_failure_to_write_a_copy_is_at_the_destination() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a"], &["f"]);
        let file = dst.join("f");

        let (outcome, _, _) = run(&copy(&[src.join("a")], &file), []);

        let Outcome::Failed {
            on, at_destination, ..
        } = outcome
        else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(
            on,
            FailedOn::Entry {
                item: 0,
                path: PathBuf::from("a"),
                dest: file,
            }
        );
        assert!(at_destination);
    }

    #[test]
    fn copying_a_directory_into_itself_is_an_error() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir_all(d.join("sub")).unwrap();

        let (outcome, _, _) = run(&copy(std::slice::from_ref(&d), &d.join("sub")), []);

        let Outcome::Failed { error, .. } = outcome else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(error.to_string(), "the destination is inside the source");
        assert!(!d.join("sub").join("d").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copying_a_directory_into_itself_through_a_link_is_an_error() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir_all(d.join("sub")).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(d.join("sub"), &link).unwrap();

        let (outcome, _, _) = run(&copy(std::slice::from_ref(&d), &link), []);

        let Outcome::Failed { error, .. } = outcome else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(error.to_string(), "the destination is inside the source");
        assert!(!d.join("sub").join("d").exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links_and_deleted_without_their_targets() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["real"], &[]);
        std::os::unix::fs::symlink("real", src.join("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", src.join("broken")).unwrap();

        let (outcome, done, _) = run(&copy(&[src.join("link"), src.join("broken")], &dst), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 2);
        assert_eq!(fs::read_link(dst.join("link")).unwrap(), Path::new("real"));
        assert_eq!(
            fs::read_link(dst.join("broken")).unwrap(),
            Path::new("nowhere")
        );

        let (outcome, done, _) = run(&delete(&[src.join("link")]), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 1);
        assert!(!src.join("link").exists());
        assert!(src.join("real").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn copying_a_link_over_a_file_puts_the_link_in_its_place() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &[], &["l"]);
        std::os::unix::fs::symlink("real", src.join("l")).unwrap();

        let (outcome, done, _) = run(
            &copy(&[src.join("l")], &dst),
            [Reply::Overwrite { all: false }],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 1);
        assert_eq!(fs::read_link(dst.join("l")).unwrap(), Path::new("real"));
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn a_link_to_a_directory_is_deleted_without_its_target() {
        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real");
        let link = dir.path().join("link");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("a"), b"a").unwrap();
        if std::os::windows::fs::symlink_dir(&real, &link).is_err() {
            return;
        }

        let (outcome, done, _) = run(&delete(std::slice::from_ref(&link)), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 1);
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(real.join("a").is_file());
    }

    #[test]
    fn moves_by_renaming_and_merges_directories() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a"], &[]);
        fs::create_dir_all(src.join("d")).unwrap();
        fs::create_dir_all(dst.join("d")).unwrap();
        fs::write(src.join("d").join("x"), b"x").unwrap();
        fs::write(src.join("d").join("y"), b"src y").unwrap();
        fs::write(dst.join("d").join("y"), b"dst y").unwrap();

        let (outcome, done, events) = run(
            &mv(&[src.join("a"), src.join("d")], &dst),
            [Reply::Skip { all: false }],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 3);
        assert!(!src.join("a").exists());
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"src a");
        assert!(dst.join("d").join("x").is_file());
        assert_eq!(fs::read(dst.join("d").join("y")).unwrap(), b"dst y");
        // The skipped file keeps its directory, and the item is not done.
        assert!(src.join("d").join("y").is_file());
        assert!(!src.join("d").join("x").exists());
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, OperationEvent::ItemDone { .. }))
                .collect::<Vec<_>>(),
            [&OperationEvent::ItemDone { index: 0 }]
        );
    }

    #[test]
    fn moving_over_a_file_overwrites_or_renames() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a", "b"], &["a", "b"]);

        let (outcome, done, _) = run(
            &mv(&[src.join("a"), src.join("b")], &dst),
            [
                Reply::Overwrite { all: false },
                Reply::Rename(OsString::from("b2")),
            ],
        );

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 2);
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"src a");
        assert_eq!(fs::read(dst.join("b")).unwrap(), b"dst b");
        assert_eq!(fs::read(dst.join("b2")).unwrap(), b"src b");
        assert!(!src.join("a").exists());
        assert!(!src.join("b").exists());
    }

    #[test]
    fn moving_onto_a_file_or_directory_of_the_other_kind_is_an_error() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["f"], &["d"]);
        fs::create_dir(src.join("d")).unwrap();
        fs::create_dir(dst.join("f")).unwrap();
        let error = |name: &str| {
            let (outcome, _, _) = run(&mv(&[src.join(name)], &dst), []);
            let Outcome::Failed { error, .. } = outcome else {
                panic!("expected a failure, got {outcome:?}");
            };
            error.to_string()
        };

        assert_eq!(error("f"), "the destination exists and is a directory");
        assert_eq!(error("d"), "the destination exists and is not a directory");
    }

    #[test]
    fn moving_a_file_onto_itself_is_an_error() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a"), b"a").unwrap();

        let (outcome, _, _) = run(
            &mv(&[dir.path().join("a")], dir.path()),
            [Reply::Overwrite { all: false }],
        );

        let Outcome::Failed { error, .. } = outcome else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(error.to_string(), "the destination is the same file");
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"a");
    }

    #[test]
    fn moving_a_broken_link_onto_itself_keeps_it() {
        let dir = TempDir::new().unwrap();
        let link = dir.path().join("l");
        if !symlink(Path::new("nowhere"), &link) {
            return;
        }

        let (outcome, _, _) = run(
            &mv(std::slice::from_ref(&link), dir.path()),
            [Reply::Overwrite { all: false }],
        );

        assert!(
            fs::symlink_metadata(&link).is_ok(),
            "the link is gone, outcome: {outcome:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn moving_a_directory_onto_itself_through_a_link_is_an_error() {
        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real");
        let link = dir.path().join("link");
        fs::create_dir_all(real.join("d").join("e")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let (outcome, _, _) = run(&mv(&[real.join("d")], &link), []);

        let left = real.join("d").join("e").is_dir();
        assert!(
            left && matches!(outcome, Outcome::Failed { .. }),
            "the tree is left: {left}, outcome: {outcome:?}"
        );
    }

    // Only a file system that ignores case finds `Dir` under `dir`.
    #[test]
    fn moving_a_directory_onto_itself_named_in_another_case_is_an_error() {
        let dir = TempDir::new().unwrap();
        let upper = dir.path().join("Dir");
        let lower = dir.path().join("dir");
        fs::create_dir_all(upper.join("e").join("deep")).unwrap();
        if !lower.is_dir() {
            return;
        }

        let (outcome, _, _) = run(&mv(&[upper.join("e")], &lower), []);

        let left = upper.join("e").join("deep").is_dir();
        assert!(
            left && matches!(outcome, Outcome::Failed { .. }),
            "the tree is left: {left}, outcome: {outcome:?}"
        );
    }

    // A move across devices cannot be set up in a temporary directory, so
    // the copy-then-remove path is exercised directly.
    #[test]
    fn moving_by_copy_removes_each_source_after_it_is_copied() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &[], &["d"]);
        fs::create_dir_all(src.join("d").join("sub")).unwrap();
        fs::write(src.join("d").join("x"), b"x").unwrap();
        fs::write(src.join("d").join("sub").join("y"), b"y").unwrap();
        fs::remove_file(dst.join("d")).unwrap();
        let (_sender, replies) = mpsc::channel();
        let events = Mutex::new(Vec::new());
        let report = |event| events.lock().unwrap().push(event);
        let nested = NestedArchives::default();
        let mut worker = Worker::new(None, &nested, &replies, &report);

        let complete = worker
            .transfer_item(&src.join("d"), &dst.join("d"), Transfer::MoveByCopy)
            .ok();

        assert_eq!(complete, Some(true));
        assert_eq!(worker.done, 4);
        assert!(!src.join("d").exists());
        assert_eq!(fs::read(dst.join("d").join("x")).unwrap(), b"x");
        assert_eq!(fs::read(dst.join("d").join("sub").join("y")).unwrap(), b"y");
    }

    #[test]
    fn a_cancellation_during_a_file_removes_the_part_written() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &[], &[]);
        fs::write(src.join("big"), vec![7; CHUNK_SIZE * 3]).unwrap();
        let (sender, replies) = mpsc::channel();
        // The progress report comes after the cancellation check that starts
        // the item, so a cancellation sent then is seen once the file is open.
        let report = |event| {
            if matches!(event, OperationEvent::Progress { .. }) {
                sender.send(Reply::Cancel).unwrap();
            }
            if let OperationEvent::Finished(outcome) = event {
                assert_eq!(outcome, Outcome::Cancelled);
            }
        };

        run_operation(
            &copy(&[src.join("big")], &dst),
            None,
            &NestedArchives::default(),
            &replies,
            &report,
        );

        assert!(!dst.join("big").exists());
        assert!(src.join("big").is_file());
    }

    #[test]
    fn a_cancellation_while_overwriting_keeps_the_destination() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &[], &["big"]);
        fs::write(src.join("big"), vec![7; CHUNK_SIZE * 3]).unwrap();
        let (sender, replies) = mpsc::channel();
        // The cancellation is in the queue behind the answer, so it is seen by
        // the check before the first chunk.
        let report = |event| {
            if matches!(event, OperationEvent::Conflict { .. }) {
                sender.send(Reply::Overwrite { all: false }).unwrap();
                sender.send(Reply::Cancel).unwrap();
            }
            if let OperationEvent::Finished(outcome) = event {
                assert_eq!(outcome, Outcome::Cancelled);
            }
        };

        run_operation(
            &copy(&[src.join("big")], &dst),
            None,
            &NestedArchives::default(),
            &replies,
            &report,
        );

        assert_eq!(fs::read(dst.join("big")).unwrap(), b"dst big");
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    }

    #[test]
    fn deletes_directories_recursively_and_read_only_files() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("ro"), b"ro").unwrap();
        fs::write(d.join("sub").join("x"), b"x").unwrap();
        let mut permissions = fs::metadata(d.join("ro")).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(d.join("ro"), permissions).unwrap();

        let (outcome, done, events) = run(&delete(std::slice::from_ref(&d)), []);

        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(done, 4);
        assert!(!d.exists());
        assert_eq!(events.last(), Some(&OperationEvent::ItemDone { index: 0 }));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_inside_a_copied_directory_fails_there() {
        let dir = TempDir::new().unwrap();
        let (src, dst) = two_dirs(&dir, &["a.txt"], &[]);
        let status = std::process::Command::new("mkfifo")
            .arg(src.join("fifo"))
            .status()
            .unwrap();
        assert!(status.success());

        let (outcome, _, _) = run(&copy(std::slice::from_ref(&src), &dst), []);

        let Outcome::Failed { on, error, .. } = outcome else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert_eq!(
            on,
            FailedOn::Entry {
                item: 0,
                path: Path::new("src").join("fifo"),
                dest: dst.clone(),
            }
        );
        assert_eq!(error.to_string(), "not a regular file");
        assert!(!dst.join("src").join("fifo").exists());
    }

    #[test]
    fn a_missing_source_fails_with_its_name_on_the_side_of_the_sources() {
        let dir = TempDir::new().unwrap();

        let (outcome, _, _) = run(&delete(&[dir.path().join("missing")]), []);

        let Outcome::Failed {
            on, at_destination, ..
        } = outcome
        else {
            panic!("expected a failure, got {outcome:?}");
        };
        assert!(
            matches!(&on, FailedOn::Entry { item: 0, path, .. } if path == Path::new("missing")),
            "{on:?}"
        );
        assert!(!at_destination);
    }

    #[test]
    fn calculates_the_size_of_files_and_directories_recursively() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir_all(d.join("e")).unwrap();
        fs::write(dir.path().join("a"), b"hello").unwrap();
        fs::write(d.join("b"), b"x").unwrap();
        fs::write(d.join("e").join("c"), b"").unwrap();

        let (outcome, _, events) = run(&calculate(&[dir.path().join("a"), d]), []);

        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 3,
                directories: 2,
                bytes: 6,
            }
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, OperationEvent::ItemDone { .. }))
        );
    }

    #[test]
    fn a_missing_target_is_reported_as_unreadable_and_the_rest_measured() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a"), b"abc").unwrap();

        let (outcome, _, events) = run(
            &calculate(&[dir.path().join("missing"), dir.path().join("a")]),
            [],
        );

        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 1,
                directories: 0,
                bytes: 3,
            }
        );
        assert_eq!(unreadable(&events), [dir.path().join("missing")]);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_directory_is_reported_and_passed_over() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("a"), b"abc").unwrap();
        fs::write(dir.path().join("b"), b"b").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        // A user who can read it anyway (root) has nothing to check.
        let readable = fs::read_dir(&locked).is_ok();

        let (outcome, _, events) = run(&calculate(&[locked.clone(), dir.path().join("b")]), []);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

        if readable {
            return;
        }
        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 1,
                directories: 0,
                bytes: 1,
            }
        );
        assert_eq!(unreadable(&events), [locked]);
    }

    #[test]
    fn links_count_as_nothing_when_calculating_the_size() {
        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real");
        let d = dir.path().join("d");
        fs::create_dir(&real).unwrap();
        fs::create_dir(&d).unwrap();
        fs::write(real.join("a"), b"abc").unwrap();
        let link = dir.path().join("link");
        if !symlink(&real, &d.join("to_dir"))
            || !symlink(&real.join("a"), &d.join("to_file"))
            || !symlink(Path::new("nowhere"), &d.join("broken"))
            || !symlink(&real, &link)
        {
            return;
        }

        let (outcome, _, _) = run(&calculate(&[d, link]), []);

        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 0,
                directories: 1,
                bytes: 0,
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn junctions_count_as_nothing_when_calculating_the_size() {
        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real");
        let d = dir.path().join("d");
        fs::create_dir(&real).unwrap();
        fs::create_dir(&d).unwrap();
        fs::write(real.join("a"), b"abc").unwrap();
        let link = dir.path().join("link");
        assert!(crate::watch::tests::junction(&real, &d.join("inner")));
        assert!(crate::watch::tests::junction(&real, &link));

        let (outcome, _, _) = run(&calculate(&[d, link]), []);

        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 0,
                directories: 1,
                bytes: 0,
            }
        );
    }

    #[test]
    fn a_cancelled_calculation_reports_no_total() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a"), b"abc").unwrap();
        let (sender, replies) = mpsc::channel();
        sender.send(Reply::Cancel).unwrap();
        let outcome = Mutex::new(None);
        let report = |event| {
            if let OperationEvent::Finished(finished) = event {
                *outcome.lock().unwrap() = Some(finished);
            }
        };

        run_operation(
            &calculate(&[dir.path().join("a")]),
            None,
            &NestedArchives::default(),
            &replies,
            &report,
        );

        assert_eq!(outcome.into_inner().unwrap(), Some(Outcome::Cancelled));
    }

    #[cfg(windows)]
    #[test]
    fn a_directory_listed_in_several_batches_is_counted_whole() {
        let dir = TempDir::new().unwrap();
        for i in 0..2000 {
            fs::write(
                dir.path().join(format!("file-with-a-long-name-{i:04}")),
                b"",
            )
            .unwrap();
        }

        let (outcome, _, _) = run(&calculate(&[dir.path().to_path_buf()]), []);

        assert_eq!(
            outcome,
            Outcome::Measured {
                files: 2000,
                directories: 1,
                bytes: 0,
            }
        );
    }

    #[test]
    fn the_size_on_disk_is_the_same_through_a_directory_as_of_the_file_itself() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir_all(d.join("e")).unwrap();
        let file = d.join("a");
        write_incompressible(&file, 1024 * 1024 + 1);
        fs::write(d.join("e").join("empty"), b"").unwrap();

        let (alone, _, _) = run(&calculate_on_disk(&[file]), []);
        let (through, _, _) = run(&calculate_on_disk(&[d]), []);

        let Outcome::Measured { bytes, .. } = alone else {
            panic!("not measured: {alone:?}");
        };
        // Space is allocated in whole sectors or clusters, so the odd length
        // cannot be the answer.
        assert!(bytes > 0 && bytes % 512 == 0, "{bytes}");
        assert_eq!(
            through,
            Outcome::Measured {
                files: 2,
                directories: 2,
                bytes,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_size_on_disk_is_the_length_rounded_up_to_whole_blocks() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("a");
        write_incompressible(&file, 70_000);

        let (outcome, _, _) = run(&calculate_on_disk(std::slice::from_ref(&file)), []);

        let Outcome::Measured { bytes, .. } = outcome else {
            panic!("not measured: {outcome:?}");
        };
        // The size of a block depends on the file system, but none is as
        // large as the file.
        assert!((70_000..140_000).contains(&bytes), "{bytes}");
        assert_eq!(bytes % 512, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_with_hard_links_takes_up_its_space_on_disk_once() {
        let dir = TempDir::new().unwrap();
        let d = dir.path().join("d");
        fs::create_dir(&d).unwrap();
        let file = d.join("a");
        write_incompressible(&file, 70_000);
        fs::hard_link(&file, d.join("b")).unwrap();
        let (alone, _, _) = run(&calculate_on_disk(std::slice::from_ref(&file)), []);
        let Outcome::Measured { bytes, .. } = alone else {
            panic!("not measured: {alone:?}");
        };

        let (on_disk, _, _) = run(&calculate_on_disk(&[d.clone(), file]), []);
        let (logical, _, _) = run(&calculate(&[d]), []);

        assert_eq!(
            on_disk,
            Outcome::Measured {
                files: 3,
                directories: 1,
                bytes,
            }
        );
        assert_eq!(
            logical,
            Outcome::Measured {
                files: 2,
                directories: 1,
                bytes: 140_000,
            }
        );
    }

    // Runs an operation, answering each conflict with the next scripted reply.
    fn run(
        spec: &OperationSpec,
        script: impl IntoIterator<Item = Reply>,
    ) -> (Outcome, usize, Vec<OperationEvent>) {
        let (sender, replies) = mpsc::channel();
        let script: Mutex<VecDeque<Reply>> = Mutex::new(script.into_iter().collect());
        let events = Mutex::new(Vec::new());
        let report = |event: OperationEvent| {
            if matches!(event, OperationEvent::Conflict { .. }) {
                answer(&sender, &script);
            }
            events.lock().unwrap().push(event);
        };
        let nested = NestedArchives::default();
        let mut worker = Worker::new(None, &nested, &replies, &report);
        let outcome = worker.run(spec);
        let done = worker.done;
        (outcome, done, events.into_inner().unwrap())
    }

    fn answer(sender: &Sender<Reply>, script: &Mutex<VecDeque<Reply>>) {
        let reply = script
            .lock()
            .unwrap()
            .pop_front()
            .expect("a conflict without a scripted reply");
        sender.send(reply).unwrap();
    }

    fn entry_fates(events: &[OperationEvent]) -> Vec<(usize, PathBuf, EntryFate)> {
        events
            .iter()
            .filter_map(|event| match event {
                OperationEvent::Entry {
                    item, path, fate, ..
                } => Some((*item, path.clone(), fate.clone())),
                _ => None,
            })
            .collect()
    }

    fn conflicts(events: &[OperationEvent]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, OperationEvent::Conflict { .. }))
            .count()
    }

    // `src` and `dst` directories, each with the named files containing
    // `src <name>` or `dst <name>`.
    fn two_dirs(dir: &TempDir, src_files: &[&str], dst_files: &[&str]) -> (PathBuf, PathBuf) {
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        for name in src_files {
            fs::write(src.join(name), format!("src {name}")).unwrap();
        }
        for name in dst_files {
            fs::write(dst.join(name), format!("dst {name}")).unwrap();
        }
        (src, dst)
    }

    fn copy(sources: &[PathBuf], dest: &Path) -> OperationSpec {
        OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Paths(sources.to_vec()),
            dest: Some(dest.to_path_buf()),
            output: None,
        }
    }

    fn mv(sources: &[PathBuf], dest: &Path) -> OperationSpec {
        OperationSpec {
            kind: OperationKind::Move,
            sources: Sources::Paths(sources.to_vec()),
            dest: Some(dest.to_path_buf()),
            output: None,
        }
    }

    fn delete(sources: &[PathBuf]) -> OperationSpec {
        OperationSpec {
            kind: OperationKind::Delete,
            sources: Sources::Paths(sources.to_vec()),
            dest: None,
            output: None,
        }
    }

    fn calculate(sources: &[PathBuf]) -> OperationSpec {
        OperationSpec {
            kind: OperationKind::CalculateSize,
            sources: Sources::Paths(sources.to_vec()),
            dest: None,
            output: None,
        }
    }

    fn unreadable(events: &[OperationEvent]) -> Vec<PathBuf> {
        events
            .iter()
            .filter_map(|event| match event {
                OperationEvent::Unreadable { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    fn calculate_on_disk(sources: &[PathBuf]) -> OperationSpec {
        OperationSpec {
            kind: OperationKind::CalculateSizeOnDisk,
            sources: Sources::Paths(sources.to_vec()),
            dest: None,
            output: None,
        }
    }

    // Data that a compressing file system cannot shrink, so that the space it
    // takes up follows its length.
    fn write_incompressible(path: &Path, len: usize) {
        let mut state: u32 = 0x1234_5678;
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state.to_le_bytes()[0]
            })
            .collect();
        fs::write(path, bytes).unwrap();
    }

    fn modified(path: &Path) -> SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }
}
