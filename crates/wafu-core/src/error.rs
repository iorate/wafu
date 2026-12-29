use std::fmt;
use std::path::PathBuf;

use thiserror::Error;

use crate::app::SpawnName;
use crate::command::Command;
use crate::external::{CommandLineError, EmptyPlaceholder};
use crate::filter::FilterError;
use crate::operation::Subject;
use crate::state::StateError;

/// An error reported by the I/O layer, flattened to a message.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct IoError {
    message: String,
}

impl IoError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// An error shown to the user in the log.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AppError {
    #[error("Cannot read {}: {source}", path.display())]
    ReadDir { path: PathBuf, source: IoError },
    #[error("Cannot watch {}: {source}", path.display())]
    Watch { path: PathBuf, source: IoError },
    #[error("Cannot use pattern \"{pattern}\": {source}")]
    InvalidPattern {
        pattern: String,
        source: FilterError,
    },
    #[error("Cannot open {}: the symbolic link is broken", path.display())]
    BrokenLink { path: PathBuf },
    #[error("Cannot {verb} {}: not a regular file", path.display())]
    NotRegularFile { verb: &'static str, path: PathBuf },
    #[error("Cannot open {}: not available; opened {}", path.display(), fallback.display())]
    Fallback { path: PathBuf, fallback: PathBuf },
    #[error("Cannot open {}: not available", path.display())]
    Unavailable { path: PathBuf },
    #[error("Cannot open {}: does not exist", path.display())]
    NotFound { path: PathBuf },
    #[error("Cannot run {command}: available only on Windows")]
    WindowsOnly { command: Command },
    #[error("Cannot run {command}: WSL is not installed")]
    NoWsl { command: Command },
    #[error("Cannot show the directory tree: {source}")]
    TreeRootFailed { source: IoError },
    #[error("Cannot run {command}: not available inside an archive")]
    InArchive { command: Command },
    #[error("Cannot run {command}: no marks")]
    NoMarks { command: Command },
    #[error("Cannot run {command}: the other pane is inside an archive")]
    IntoArchive { command: Command },
    #[error(
        "Cannot compress {} from {} to {}: {reason}",
        Subject(names.as_slice()),
        dir.display(),
        path.display()
    )]
    BadArchive {
        names: Vec<String>,
        dir: PathBuf,
        path: PathBuf,
        reason: &'static str,
    },
    #[error("Config: {}:{line}: {message}", path.display())]
    ConfigSyntax {
        path: PathBuf,
        line: usize,
        message: String,
    },
    #[error("Cannot read {}: {source}", path.display())]
    ConfigUnreadable { path: PathBuf, source: IoError },
    #[error("Cannot read {}: circular extends", path.display())]
    ConfigCycle { path: PathBuf },
    #[error("Cannot read {}: {source}", path.display())]
    StateUnreadable { path: PathBuf, source: StateError },
    #[error("Cannot run {command}: unknown command")]
    UnknownCommand { command: Command },
    #[error("Cannot start {command}: {line}: {source}")]
    InvalidCommandLine {
        command: Command,
        line: String,
        source: CommandLineError,
    },
    #[error("Cannot run {command}: {source}")]
    EmptyPlaceholder {
        command: Command,
        source: EmptyPlaceholder,
    },
    #[error("Cannot start {program}: {source}")]
    EmptyEditorPlaceholder {
        program: String,
        source: EmptyPlaceholder,
    },
    #[error("Cannot start {name}: {line}: {source}")]
    SpawnFailed {
        name: SpawnName,
        line: String,
        source: IoError,
    },
    #[error("Cannot read the login shell's environment: {source}")]
    ShellEnvFailed { source: IoError },
    #[error("Cannot start a new window{}: {source}", if *as_admin { " as administrator" } else { "" })]
    NewWindowFailed { as_admin: bool, source: IoError },
    #[error("{} exited with status {code}: {line}", Ended(name))]
    ExitedWithStatus {
        name: SpawnName,
        code: i32,
        line: String,
    },
    #[error("{} was terminated by a signal: {line}", Ended(name))]
    TerminatedBySignal { name: SpawnName, line: String },
    #[error("Cannot run {command}: the other pane has no location")]
    NoOtherLocation { command: Command },
    #[error("Cannot rename {old} -> {new} in {}: {source}", dir.display())]
    RenameFailed {
        dir: PathBuf,
        old: String,
        new: String,
        source: IoError,
    },
    #[error("Cannot rename {old} -> {new} in {}: {reason}", dir.display())]
    BadNewName {
        dir: PathBuf,
        old: String,
        new: String,
        reason: &'static str,
    },
    #[error("Cannot rename {name} in {}: {reason}", dir.display())]
    BadRenameTarget {
        dir: PathBuf,
        name: String,
        reason: &'static str,
    },
    #[error(
        "Cannot {action}: {} in {place} {}",
        Subject(names.as_slice()),
        problem.predicate(names.len())
    )]
    BadTargets {
        action: String,
        names: Vec<String>,
        place: String,
        problem: TargetProblem,
    },
    #[error("Cannot {verb} {}: {reason}", path.display())]
    BadTargetName {
        verb: &'static str,
        path: PathBuf,
        reason: &'static str,
    },
    #[error("Cannot {verb} {}: a link inside an archive leads nowhere until extracted", path.display())]
    LinkInArchive { verb: &'static str, path: PathBuf },
    #[error("Cannot create {kind}{} in {}: {source}", name.display(), dir.display())]
    CreateFailed {
        kind: &'static str,
        name: PathBuf,
        dir: PathBuf,
        source: IoError,
    },
    #[error("Cannot create {kind}{name} in {}: {reason}", dir.display())]
    BadCreateName {
        kind: &'static str,
        name: String,
        dir: PathBuf,
        reason: &'static str,
    },
    #[error("Cannot copy {what} to the clipboard: {source}")]
    ClipboardFailed { what: String, source: IoError },
    #[error("Cannot run {command}: the pane has no location")]
    NoLocation { command: Command },
    #[error("Cannot run {}: the clipboard has no files", Command::PasteFiles)]
    NoFilesToPaste,
    #[error("Cannot run {}: another command is in progress", Command::PasteFiles)]
    PasteInterrupted,
    #[error("Cannot read the clipboard: {source}")]
    ClipboardReadFailed { source: IoError },
    #[error("Cannot open {}: {source}", path.display())]
    OpenFailed { path: PathBuf, source: IoError },
    #[error("Cannot preview {}: {source}", path.display())]
    PreviewFailed { path: PathBuf, source: IoError },
    #[error("Cannot show the shell menu: {source}")]
    ShellMenuFailed { source: IoError },
    #[error("Cannot drag: not available inside an archive")]
    DragInArchive,
    #[error("Cannot drag {target}: {source}")]
    DragFailed { target: String, source: IoError },
    #[error("Cannot read free space of {}: {source}", path.display())]
    FreeSpaceFailed { path: PathBuf, source: IoError },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetProblem {
    Ending,
    Link,
    LinkDragged,
    LinkInArchive,
    NotUtf8,
}

impl TargetProblem {
    fn predicate(self, count: usize) -> &'static str {
        match (self, count) {
            (Self::Ending, 1) => {
                "has a name that ends with a dot or a space, which Windows does not allow"
            }
            (Self::Ending, _) => {
                "have names that end with a dot or a space, which Windows does not allow"
            }
            (Self::Link, 1) => "is a link, which cannot be put on the clipboard",
            (Self::Link, _) => "are links, which cannot be put on the clipboard",
            (Self::LinkDragged, 1) => "is a link, which cannot be dragged to another application",
            (Self::LinkDragged, _) => "are links, which cannot be dragged to another application",
            (Self::LinkInArchive, 1) => {
                "is a link inside an archive, which leads nowhere until extracted"
            }
            (Self::LinkInArchive, _) => {
                "are links inside an archive, which lead nowhere until extracted"
            }
            (Self::NotUtf8, 1) => "has a name that is not valid UTF-8",
            (Self::NotUtf8, _) => "have names that are not valid UTF-8",
        }
    }
}

struct Ended<'a>(&'a SpawnName);

impl fmt::Display for Ended<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            SpawnName::Editor => f.write_str("Editor"),
            SpawnName::Command(command) => write!(f, "Command {command}"),
        }
    }
}
