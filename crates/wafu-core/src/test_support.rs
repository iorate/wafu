use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::app::{
    App, Change, ConfigContent, ConfigFile, ConfigSource, Effect, IoEvent, MouseInput, Msg, Os,
    ReadError, Resolved, Side, Start,
};
use crate::entry::{Directory, Entry, EntryKind, SpecialKind};
use crate::error::IoError;
use crate::key::{Key, KeyBase, KeyInput};
use crate::location::Passwords;
use crate::operation::{OperationEvent, OperationSpec, Outcome};
use crate::pane::RequestId;
use crate::path::normalize;
use crate::popup::Popup;
use crate::preview::{Document, ImageData};
use crate::state::{StateError, StateFile};
use crate::view::{PopupItem, PreviewContent, View};

pub(crate) const APP_NAME: &str = concat!("wafu ", env!("CARGO_PKG_VERSION"));
pub(crate) const HOME: &str = "/home/user";
pub(crate) const LEFT: &str = HOME;
pub(crate) const RIGHT: &str = "/tmp";
pub(crate) const CONFIG_PATH: &str = "/home/user/.config/wafu/config.toml";
pub(crate) const STATE_PATH: &str = "/home/user/.local/state/wafu/state.toml";

// Drives an `App` with messages and records the effects, so that scenario
// tests read like a script: press a key, answer an I/O request, look at the view.
pub(crate) struct Harness {
    app: App,
    effects: Vec<Effect>,
    requests: [Option<RequestId>; 2],
    resolves: [Option<RequestId>; 2],
    preview_request: Option<RequestId>,
    drives_request: Option<RequestId>,
    browse_request: Option<RequestId>,
}

impl Harness {
    // Starts on Linux with both panes loaded empty, so that keys work at once.
    pub(crate) fn start(left: &str, right: &str) -> Self {
        Self::start_on(Os::Linux, left, right)
    }

    pub(crate) fn start_on(os: Os, left: &str, right: &str) -> Self {
        let mut harness = Self::start_both_pending(os, left, right);
        harness.load(Side::Left, Vec::new());
        harness.load(Side::Right, Vec::new());
        harness
    }

    pub(crate) fn start_with_config(left: &str, right: &str, config: &str) -> Self {
        let mut harness = Self::start_from(start_msg_with(
            Os::Linux,
            Some(left),
            Some(right),
            config_source(config),
            Ok(None),
        ));
        harness.resolve(Side::Left, left, None);
        harness.resolve(Side::Right, right, None);
        harness.load(Side::Left, Vec::new());
        harness.load(Side::Right, Vec::new());
        harness
    }

    // Starts with both panes waiting for their listings.
    pub(crate) fn start_both_pending(os: Os, left: &str, right: &str) -> Self {
        let mut harness = Self::start_unresolved(os, left, right);
        harness.resolve(Side::Left, left, None);
        harness.resolve(Side::Right, right, None);
        harness
    }

    // Starts without answering the resolves, for tests of the start-up itself.
    pub(crate) fn start_unresolved(os: Os, left: &str, right: &str) -> Self {
        Self::start_from(start_msg(os, Some(left), Some(right)))
    }

    // Starts from a `Start` message built by `start_msg` and changed as the
    // test needs, answering only the request for the login shell's
    // environment, so that programs start at once.
    pub(crate) fn start_from(msg: Msg) -> Self {
        let mut harness = Self::start_raw(msg);
        if harness.effects.contains(&Effect::LoadShellEnv) {
            harness.send(Msg::Io(IoEvent::ShellEnvLoaded { error: None }));
        }
        harness
    }

    // Starts without answering anything, for tests of the login shell's
    // environment.
    pub(crate) fn start_raw(msg: Msg) -> Self {
        let mut harness = Self {
            app: App::new(),
            effects: Vec::new(),
            requests: [None, None],
            resolves: [None, None],
            preview_request: None,
            drives_request: None,
            browse_request: None,
        };
        harness.send(msg);
        harness
    }

    pub(crate) fn send(&mut self, msg: Msg) {
        let effects = self.app.update(msg);
        for effect in &effects {
            match effect {
                Effect::ReadDir { side, request, .. } => {
                    self.requests[side.index()] = Some(*request);
                }
                Effect::Resolve { side, request, .. } => {
                    self.resolves[side.index()] = Some(*request);
                }
                Effect::LoadPreview { request, .. } | Effect::LoadImage { request, .. } => {
                    self.preview_request = Some(*request);
                }
                Effect::ListDrives { request, .. } => self.drives_request = Some(*request),
                Effect::PickDirectory { request, .. }
                | Effect::PickDirectoryInTree { request, .. } => {
                    self.browse_request = Some(*request);
                }
                _ => {}
            }
        }
        self.effects.extend(effects);
    }

    // Reloads the configuration from text, as the watch does after an edit.
    pub(crate) fn config(&mut self, text: &str) {
        self.config_files(vec![config_text(CONFIG_PATH, text)]);
    }

    pub(crate) fn config_files(&mut self, files: Vec<ConfigFile>) {
        self.send(Msg::Io(IoEvent::ConfigLoaded { files }));
    }

    // Presses a key written as in the configuration, simulating what the UI would deliver.
    pub(crate) fn press(&mut self, key: &str) {
        let key: Key = key.parse().expect("test key should parse");
        let text = match key.base {
            KeyBase::Char(c) if c.is_ascii_alphabetic() && !key.shift => {
                c.to_ascii_lowercase().to_string()
            }
            KeyBase::Char(c) => c.to_string(),
            KeyBase::Named(named) => named.to_string(),
        };
        self.send(Msg::Key(KeyInput {
            text,
            ctrl: key.ctrl,
            shift: key.shift,
            alt: key.alt,
        }));
    }

    // Edits the popup's first input field, as the UI does after every keystroke.
    pub(crate) fn edit(&mut self, text: &str) {
        self.edit_field(0, text);
    }

    pub(crate) fn edit_field(&mut self, field: usize, text: &str) {
        self.send(Msg::InputChanged {
            field,
            text: text.to_owned(),
        });
    }

    pub(crate) fn click(&mut self, side: Side, row: usize) {
        self.send(Msg::Mouse(MouseInput::Click { side, row }));
    }

    pub(crate) fn double_click(&mut self, side: Side, row: usize) {
        self.send(Msg::Mouse(MouseInput::Click { side, row }));
        self.send(Msg::Mouse(MouseInput::DoubleClick { side, row }));
    }

    pub(crate) fn wheel(&mut self, side: Side, rows: i32) {
        self.send(Msg::Mouse(MouseInput::Wheel { side, rows }));
    }

    pub(crate) fn popup_click(&mut self, row: usize) {
        self.send(Msg::Mouse(MouseInput::PopupClick { row }));
    }

    pub(crate) fn popup_double_click(&mut self, row: usize) {
        self.send(Msg::Mouse(MouseInput::PopupClick { row }));
        self.send(Msg::Mouse(MouseInput::PopupDoubleClick { row }));
    }

    pub(crate) fn popup_wheel(&mut self, rows: i32) {
        self.send(Msg::Mouse(MouseInput::PopupWheel { rows }));
    }

    pub(crate) fn scroll_to(&mut self, side: Side, top: usize) {
        self.send(Msg::Mouse(MouseInput::ScrollTo { side, top }));
    }

    pub(crate) fn viewport(&mut self, side: Side, rows: usize) {
        self.send(Msg::ViewportRows { side, rows });
    }

    pub(crate) fn preview_rows(&mut self, rows: usize) {
        self.send(Msg::PreviewRows {
            area: Some(rows),
            lines: Vec::new(),
        });
    }

    pub(crate) fn preview_double_click(&mut self) {
        self.send(Msg::Mouse(MouseInput::PreviewDoubleClick));
    }

    pub(crate) fn preview_wheel(&mut self, rows: i32) {
        self.send(Msg::Mouse(MouseInput::PreviewWheel { rows }));
    }

    pub(crate) fn preview_line_rows(&mut self, reports: &[(usize, usize)]) {
        self.send(Msg::PreviewRows {
            area: None,
            lines: reports.to_vec(),
        });
    }

    // Plays the UI: reports how many rows each line it was handed takes, as
    // `rows` makes of its text, until a round of reports changes nothing.
    // Returns the number of rounds, that last one included.
    pub(crate) fn measure(&mut self, rows: impl Fn(&str) -> usize) -> usize {
        for round in 1..=10 {
            let view = self.view();
            let ranges = &view.log.ranges;
            let reports = [&ranges.before, &ranges.shown, &ranges.tail]
                .into_iter()
                .flat_map(Clone::clone)
                .map(|index| (index, rows(&view.log.lines[index])))
                .collect();
            self.send(Msg::LogLineRows { reports });
            if let Some(PreviewContent::Lines {
                lines,
                before,
                tail,
                ..
            }) = view.preview.as_ref().map(|preview| &preview.content)
            {
                let lines = lines
                    .iter()
                    .chain(before)
                    .chain(tail)
                    .map(|line| (line.index, rows(&line.text)))
                    .collect();
                self.send(Msg::PreviewRows { area: None, lines });
            }
            if self.view() == view {
                return round;
            }
        }
        panic!("the view should settle");
    }

    pub(crate) fn preview_loaded(&mut self, document: Document) {
        let request = self.latest_preview_request();
        self.send(Msg::Io(IoEvent::PreviewLoaded {
            request,
            result: Ok(document),
        }));
    }

    pub(crate) fn fail_preview(&mut self, error: ReadError) {
        let request = self.latest_preview_request();
        self.send(Msg::Io(IoEvent::PreviewLoaded {
            request,
            result: Err(error),
        }));
    }

    // Answers the latest image request with a blank image of the given size.
    pub(crate) fn image_loaded(&mut self, width: u32, height: u32) {
        let request = self.latest_preview_request();
        self.send(Msg::Io(IoEvent::ImageLoaded {
            request,
            result: Ok(ImageData {
                width,
                height,
                rgba: vec![0; (width * height * 4) as usize],
            }),
        }));
    }

    pub(crate) fn fail_image(&mut self, error: ReadError) {
        let request = self.latest_preview_request();
        self.send(Msg::Io(IoEvent::ImageLoaded {
            request,
            result: Err(error),
        }));
    }

    pub(crate) fn latest_preview_request(&self) -> RequestId {
        self.preview_request
            .expect("a LoadPreview or LoadImage request should have been issued")
    }

    pub(crate) fn preview_lines(&self) -> Vec<String> {
        self.preview_content()
            .into_iter()
            .map(|line| line.text)
            .collect()
    }

    pub(crate) fn preview_numbers(&self) -> Vec<String> {
        self.preview_content()
            .into_iter()
            .map(|line| line.number)
            .collect()
    }

    fn preview_content(&self) -> Vec<crate::view::PreviewLine> {
        match self.view().preview.map(|preview| preview.content) {
            Some(PreviewContent::Lines { lines, .. }) => lines,
            other => panic!("expected a lines preview, got {other:?}"),
        }
    }

    // Delivers a listing to a side: answers its pending read, or, when none
    // is pending, reports a change first so that the side reads again.
    pub(crate) fn load(&mut self, side: Side, entries: Vec<Entry>) {
        self.load_directory(side, Directory { own: None, entries });
    }

    // Like `load`, with the location itself as an entry.
    pub(crate) fn load_directory(&mut self, side: Side, directory: Directory) {
        if self.app.pane(side).loading().is_none() {
            self.changed(side);
        }
        let request = self.latest_request(side);
        self.send(Msg::Io(IoEvent::DirLoaded {
            side,
            request,
            result: Ok(directory),
        }));
    }

    pub(crate) fn need_password(&mut self, side: Side, level: usize, retry: bool) {
        let request = self.latest_request(side);
        self.send(Msg::Io(IoEvent::DirLoaded {
            side,
            request,
            result: Err(ReadError::PasswordRequired { level, retry }),
        }));
    }

    pub(crate) fn fail_load(&mut self, side: Side, message: &str) {
        let request = self.latest_request(side);
        self.send(Msg::Io(IoEvent::DirLoaded {
            side,
            request,
            result: Err(ReadError::Failed(IoError::new(message))),
        }));
    }

    // Answers the latest `Resolve` request of a side with a directory and,
    // optionally, a file to put the cursor on.
    pub(crate) fn resolve(&mut self, side: Side, dir: &str, file: Option<&str>) {
        let request = self.latest_resolve(side);
        self.send(Msg::Io(IoEvent::Resolved {
            side,
            request,
            result: Some(Resolved {
                dir: PathBuf::from(dir),
                file: file.map(OsString::from),
            }),
        }));
    }

    // Answers the latest `Resolve` request of a side with "nothing exists".
    pub(crate) fn fail_resolve(&mut self, side: Side) {
        let request = self.latest_resolve(side);
        self.send(Msg::Io(IoEvent::Resolved {
            side,
            request,
            result: None,
        }));
    }

    pub(crate) fn vanish(&mut self, side: Side, ancestor: &str, entries: Vec<Entry>) {
        self.changed(side);
        self.fail_load(side, "No such file or directory");
        self.resolve(side, ancestor, None);
        self.load(side, entries);
        self.take_effects();
    }

    pub(crate) fn operation(&mut self, event: OperationEvent) {
        self.send(Msg::Io(IoEvent::Operation(event)));
    }

    pub(crate) fn finish(&mut self, outcome: Outcome) {
        self.operation(OperationEvent::Finished(outcome));
    }

    pub(crate) fn right_click(&mut self, side: Side, row: usize) {
        self.send(Msg::Mouse(MouseInput::RightClick { side, row }));
    }

    pub(crate) fn drag(&mut self, side: Side, row: usize) {
        self.send(Msg::Mouse(MouseInput::DragStart { side, row }));
    }

    // Enters the archive under the cursor with Enter and answers the read
    // with the given entries.
    pub(crate) fn enter_archive(&mut self, side: Side, entries: Vec<Entry>) {
        self.press("Enter");
        self.load(side, entries);
    }

    // Takes the `StartOperation` out of the recorded effects.
    pub(crate) fn start_operation(&mut self) -> Option<OperationSpec> {
        self.take_effects()
            .into_iter()
            .find_map(|effect| match effect {
                Effect::StartOperation(spec) => Some(spec),
                _ => None,
            })
    }

    pub(crate) fn changed_result(&mut self, change: Change, error: Option<&str>) {
        self.send(Msg::Io(IoEvent::Changed {
            change,
            error: error.map(IoError::new),
        }));
    }

    pub(crate) fn drives(&mut self, letters: &[char]) {
        let request = self.latest_drives();
        self.send(Msg::Io(IoEvent::Drives {
            request,
            letters: letters.to_vec(),
        }));
    }

    pub(crate) fn pick(&mut self, path: Option<PathBuf>) {
        let request = self.latest_browse();
        self.send(Msg::Io(IoEvent::DirectoryPicked { request, path }));
    }

    // Reports a change in the directory a side is showing.
    pub(crate) fn changed(&mut self, side: Side) {
        let path = self.app.pane(side).location().base.clone();
        self.send(Msg::Io(IoEvent::LocationChanged { side, path }));
    }

    pub(crate) fn latest_request(&self, side: Side) -> RequestId {
        self.requests[side.index()].expect("a ReadDir request should have been issued")
    }

    pub(crate) fn latest_resolve(&self, side: Side) -> RequestId {
        self.resolves[side.index()].expect("a Resolve request should have been issued")
    }

    pub(crate) fn latest_drives(&self) -> RequestId {
        self.drives_request
            .expect("a ListDrives request should have been issued")
    }

    pub(crate) fn latest_browse(&self) -> RequestId {
        self.browse_request
            .expect("a PickDirectory or PickDirectoryInTree request should have been issued")
    }

    pub(crate) fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub(crate) fn app(&self) -> &App {
        &self.app
    }

    pub(crate) fn popup(&self) -> Option<&Popup> {
        self.app.popup()
    }

    pub(crate) fn view(&self) -> View {
        self.app.view()
    }

    pub(crate) fn names(&self, side: Side) -> Vec<String> {
        let view = self.view();
        let pane = match side {
            Side::Left => view.left,
            Side::Right => view.right,
        };
        pane.rows
            .iter()
            .map(|row| format!("{}{}", row.name, row.extension))
            .collect()
    }

    pub(crate) fn marks(&self, side: Side) -> Vec<String> {
        self.app
            .pane(side)
            .marked_entries()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect()
    }

    pub(crate) fn cursor_name(&self, side: Side) -> String {
        let pane = self.app.pane(side);
        pane.cursor_entry().map_or_else(
            || "..".to_owned(),
            |entry| entry.name.to_string_lossy().into_owned(),
        )
    }

    // Leaves out the line every start logs.
    pub(crate) fn log(&self) -> Vec<String> {
        let view = self.view();
        let lines = &view.log.lines[..];
        let lines = match lines.split_first() {
            Some((first, rest)) if first.starts_with("Started wafu ") => rest,
            _ => lines,
        };
        lines.iter().map(ToString::to_string).collect()
    }

    pub(crate) fn archive_passwords(&self, side: Side) -> Passwords {
        self.app.pane(side).archive_passwords().clone()
    }

    pub(crate) fn history(&self, side: Side) -> Vec<String> {
        self.app
            .pane(side)
            .history()
            .items()
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    }

    pub(crate) fn popup_fields(&self) -> Vec<String> {
        self.view()
            .popup
            .map(|popup| popup.fields.into_iter().map(|field| field.text).collect())
            .unwrap_or_default()
    }

    pub(crate) fn popup_items(&self) -> Vec<PopupItem> {
        self.view()
            .popup
            .and_then(|popup| popup.items)
            .unwrap_or_default()
    }

    pub(crate) fn popup_labels(&self) -> Vec<String> {
        self.popup_items()
            .into_iter()
            .map(|item| item.label)
            .collect()
    }
}

// The rows a line takes when this many characters fit in a row.
pub(crate) fn rows_at(width: usize) -> impl Fn(&str) -> usize {
    move |text| text.chars().count().div_ceil(width).max(1)
}

// A `Start` on the given OS with an empty configuration and no state file.
pub(crate) fn start_msg(os: Os, left: Option<&str>, right: Option<&str>) -> Msg {
    start_msg_with(os, left, right, config_source(""), Ok(None))
}

pub(crate) fn config_source(text: &str) -> ConfigSource {
    ConfigSource::Read(vec![config_text(CONFIG_PATH, text)])
}

pub(crate) fn config_text(path: &str, text: &str) -> ConfigFile {
    config_file(path, ConfigContent::Text(text.to_owned()))
}

pub(crate) fn config_file(path: &str, content: ConfigContent) -> ConfigFile {
    ConfigFile {
        path: PathBuf::from(path),
        content,
    }
}

pub(crate) fn start_msg_with(
    os: Os,
    left: Option<&str>,
    right: Option<&str>,
    config: ConfigSource,
    state: Result<Option<StateFile>, StateError>,
) -> Msg {
    Msg::Start(Box::new(Start {
        left: left.map(PathBuf::from),
        right: right.map(PathBuf::from),
        home: PathBuf::from(HOME),
        os,
        elevated: false,
        config_path: PathBuf::from(CONFIG_PATH),
        config,
        state,
        state_read_from: PathBuf::from(STATE_PATH),
        inherited: false,
    }))
}

pub(crate) fn path(dir: &str, name: &str) -> PathBuf {
    PathBuf::from(dir).join(name)
}

// A place as a pane shows it: normalized, so with the separator of the OS
// running the test.
pub(crate) fn shown_place(path: &str) -> String {
    normalize(Path::new(path)).display().to_string()
}

// A path built from a pane's place, normalized like the place. A path that
// comes from an I/O event is shown as it came, so `path` gives that one.
pub(crate) fn shown(dir: &str, name: &str) -> String {
    normalize(&path(dir, name)).display().to_string()
}

pub(crate) fn file(name: &str) -> Entry {
    Entry {
        name: OsString::from(name),
        kind: EntryKind::File { executable: false },
        size: 0,
        modified: None,
        hidden: false,
        permissions: None,
        link_target: None,
    }
}

pub(crate) fn executable(name: &str) -> Entry {
    Entry {
        kind: EntryKind::File { executable: true },
        ..file(name)
    }
}

pub(crate) fn dir(name: &str) -> Entry {
    Entry {
        kind: EntryKind::Dir,
        ..file(name)
    }
}

pub(crate) fn special(name: &str, kind: SpecialKind) -> Entry {
    Entry {
        kind: EntryKind::Special(kind),
        ..file(name)
    }
}

// The passwords of the first levels, in order.
pub(crate) fn passwords(levels: &[Option<&str>]) -> Passwords {
    let mut passwords = Passwords::default();
    for (level, password) in levels.iter().enumerate() {
        passwords.set(level, password.map(ToOwned::to_owned));
    }
    passwords
}
