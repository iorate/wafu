use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use crate::app::{ColorScheme, Os};
use crate::config::{
    Color, Colors, ColorsConfig, Config, SizeFormat, Theme, TimeFormat, byte_count,
    monospace_family,
};
use crate::entry::{Entry, EntryKind, SpecialKind, TargetKind};
use crate::listing::SortSpec;
use crate::operation::plural;
use crate::pane::Pane;
use crate::preview::ImageData;
use crate::text::hide_unprintable;

/// A read-only snapshot of the state for rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub title: String,
    pub left: PaneView,
    pub right: PaneView,
    pub log: LogView,
    /// The cursor entry of the active pane, spelled out under the panes.
    pub status: String,
    pub popup: Option<PopupView>,
    pub preview: Option<PreviewView>,
    /// Whether the log is hidden for the preview.
    pub hide_log: bool,
    /// Width of the left pane as a percentage of the window.
    pub split_percent: u8,
    /// Decided here and not reported back by the UI, which would not do so
    /// before the first change.
    pub log_rows: usize,
    /// Shared with the application; the same allocation is returned until the
    /// configuration changes.
    pub style: Arc<Style>,
}

/// How the window looks, taken from the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    /// `Auto` only while the OS has not reported its color scheme.
    pub theme: Theme,
    /// The text the size column is made wide enough for.
    pub size_sample: String,
    /// The text the time column is made wide enough for.
    pub time_sample: String,
    /// The text the extension column is made wide enough for.
    pub extension_sample: String,
    /// The text the name column keeps at least the width of.
    pub name_sample: String,
    /// How opaque the names of hidden entries are, in percent.
    pub hidden_opacity: u8,
    pub fonts: Fonts,
    pub colors: ColorSet,
}

/// The fonts of each area, with every fallback already applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fonts {
    pub path: ResolvedFont,
    pub filelist: ResolvedFont,
    pub info: ResolvedFont,
    pub log: ResolvedFont,
    pub status: ResolvedFont,
    pub preview: ResolvedFont,
    pub popup: ResolvedFont,
}

/// A font to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFont {
    pub family: String,
    /// In pixels.
    pub size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorSet {
    pub light: Colors,
    pub dark: Colors,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneView {
    pub path: String,
    /// Shared with the pane; the same allocation is returned until the listing changes.
    pub rows: Arc<[RowView]>,
    /// Whether each row is marked. Same sharing as `rows`.
    pub marks: Arc<[bool]>,
    /// The cursor row, present only for the active pane.
    pub cursor: Option<usize>,
    pub scroll_top: usize,
    /// Whether the watch of the location failed.
    pub unwatched: bool,
    /// The lines under the rows: how many entries are shown and marked, then
    /// how they are sorted and filtered, in one line or two.
    pub info: Vec<String>,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub kind: RowKind,
    pub name: String,
    /// The extension with its leading dot, or empty.
    pub extension: String,
    /// The mark `ls -F` prints after the name (`/`, `*`, `@`, `|`, `=`), or empty.
    pub marker: &'static str,
    pub size: String,
    pub modified: String,
    /// Whether the entry is a hidden one, which is drawn dimmed.
    pub hidden: bool,
    /// What the row takes in place of the text color; set only for `File`.
    pub extension_color: ExtensionColor,
}

/// The color an extension gives a row in each theme, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtensionColor {
    pub light: Option<Color>,
    pub dark: Option<Color>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogView {
    /// Shared with the log; the same allocation is returned until the lines change.
    pub lines: Arc<[Arc<str>]>,
    /// The line at the top of the area.
    pub scroll_top: usize,
    /// The furthest the top can go: from it, the last lines fit in the area.
    /// Zero when everything fits.
    pub end: usize,
    pub ranges: LineRanges,
    /// Changes whenever the lines are renumbered or cleared: lines that read
    /// the same as before may then lack their rows.
    pub generation: usize,
}

/// The lines of a scrolled area, by index, that the UI lays out or only
/// measures. Every one of them reports how many rows it takes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineRanges {
    /// Shown from the top of the area, as many lines as it has rows.
    pub shown: Range<usize>,
    /// Measured only: as many lines before the top as the area has rows.
    pub before: Range<usize>,
    /// Measured only: the last lines, as many as the area has rows, that are
    /// neither shown nor among `before`.
    pub tail: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PopupView {
    pub title: String,
    /// A line shown under the title.
    pub message: Option<String>,
    /// The input fields, if the popup has any. The first one takes the focus.
    pub fields: Vec<InputField>,
    /// A dimmed line after the fields and before the list.
    pub note: Option<String>,
    pub items: Option<Vec<PopupItem>>,
    /// The selected item, if the popup has a list.
    pub cursor: Option<usize>,
    /// A list that only shows its items, each wrapped to as many rows as it
    /// takes. It sits above `items` when the popup has both.
    pub lines: Option<PopupLines>,
    /// The first visible row of the list.
    pub scroll_top: usize,
    /// Reports work going on in the background; the UI may delay showing it.
    pub progress: bool,
    /// Changes each time a popup opens or another takes its place, so that the
    /// UI can tell a new popup from one that has only changed. For a progress
    /// popup it changes when the popup comes to report another wait, which
    /// the UI delays afresh.
    pub generation: usize,
}

/// One input field of a popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputField {
    /// Shown beside the field when the popup has more than one.
    pub label: &'static str,
    pub text: String,
    /// Hides what is typed, as for a password.
    pub secret: bool,
    /// The part of the text to select when the field opens, as byte offsets;
    /// equal offsets put the caret there without selecting anything. The
    /// whole text is selected when this is `None`.
    pub select: Option<(usize, usize)>,
}

impl InputField {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self {
            label: "",
            text,
            secret: false,
            select: None,
        }
    }
}

/// The list of [`PopupView::lines`]: the items that the UI lays out or only
/// measures, as in [`LineRanges`], each of which reports how many rows it
/// takes, and where the list is scrolled to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PopupLines {
    /// Shown from the top of the list.
    pub shown: Vec<PopupLine>,
    pub before: Vec<PopupLine>,
    pub tail: Vec<PopupLine>,
    /// The item at the top of the list.
    pub scroll_top: usize,
    /// How many items the list has.
    pub count: usize,
    /// The furthest the top can go, as in [`LogView`].
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupLine {
    /// Counted from zero among all the items.
    pub index: usize,
    pub text: String,
}

/// One row of a popup's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupItem {
    pub label: String,
    /// Shown dimmed at the right end: the letter that picks the row, or the
    /// keys bound to a command in the palette.
    pub detail: String,
    pub kind: ItemKind,
}

impl PopupItem {
    #[must_use]
    pub fn separator() -> Self {
        Self {
            label: String::new(),
            detail: String::new(),
            kind: ItemKind::Separator,
        }
    }
}

/// How a popup row behaves and is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// A row that is run and closes the popup.
    Choice,
    /// A checkbox that is flipped without closing the popup.
    Check(bool),
    /// A line between groups of rows; the cursor skips it.
    Separator,
}

/// An open preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewView {
    pub placement: PreviewPlacement,
    pub content: PreviewContent,
    /// Whether the entry whose image or message is on screen is marked.
    /// Never set for a document.
    pub marked: bool,
}

/// Where a preview is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewPlacement {
    /// In place of both panes.
    Full,
    /// In place of the left pane, with the right pane still shown.
    LeftPane,
    /// In place of the right pane, with the left pane still shown.
    RightPane,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewContent {
    /// The lines of a document preview: `lines` are shown from the top of the
    /// area, and `before` and `tail` are only measured, as in [`LineRanges`].
    /// Empty while the file is being read. `digits` is the width of the line
    /// number column; zero when there are no numbers. `hex_dump` is set when
    /// the lines are a hex dump, whose columns are two characters apart.
    /// `generation` changes whenever the document is read or shown another
    /// way, when lines that read the same have to be measured again.
    /// `scroll_top` is the line at the top of the area out of `line_count`,
    /// and `end` the furthest the top can go, as in [`LogView`].
    Lines {
        generation: usize,
        lines: Vec<PreviewLine>,
        before: Vec<PreviewLine>,
        tail: Vec<PreviewLine>,
        scroll_top: usize,
        line_count: usize,
        end: usize,
        digits: usize,
        hex_dump: bool,
    },
    /// An image, or nothing when the cursor is not on an image.
    Image(Option<SharedImage>),
    /// Why an image could not be shown.
    Message(String),
}

/// One line of a document preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLine {
    /// Counted from zero among the lines of the document as shown.
    pub index: usize,
    /// The line number, or the offset of a hex dump line; empty for a
    /// continued line and for the note about truncation.
    pub number: String,
    pub text: String,
}

/// An image shared with the application. Equality is by identity, so that
/// comparing two views never compares pixels.
#[derive(Debug, Clone)]
pub struct SharedImage(pub Arc<ImageData>);

impl PartialEq for SharedImage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedImage {}

/// What a row shows, for its color. Each variant takes the color of the same
/// name, except `File`, which takes the text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Dir,
    File,
    /// An executable file.
    Exec,
    /// A symbolic link that can be followed, whatever it points to.
    Link,
    /// A broken symbolic link.
    LinkBroken,
    /// A FIFO or a device.
    Special,
    Socket,
}

impl Style {
    pub(crate) fn from_config(config: &Config, os: Os, scheme: Option<ColorScheme>) -> Self {
        let font = &config.font;
        let filelist = &config.filelist;
        let monospace = monospace_family(os);
        let resolve = |area: &crate::config::Font| {
            let (family, size) = area.resolve(&font.default, monospace);
            ResolvedFont { family, size }
        };
        Self {
            theme: match (config.colors.theme, scheme) {
                (Theme::Auto, Some(ColorScheme::Light)) => Theme::Light,
                (Theme::Auto, Some(ColorScheme::Dark)) => Theme::Dark,
                (theme, _) => theme,
            },
            size_sample: filelist.size_format.column_sample(filelist.size_digits),
            time_sample: filelist.time_format.column_sample(),
            extension_sample: format!(".{}", "0".repeat(filelist.extension_chars)),
            name_sample: "0".repeat(filelist.min_name_chars),
            hidden_opacity: config.colors.hidden_opacity,
            fonts: Fonts {
                path: resolve(&font.path),
                filelist: resolve(&font.filelist),
                info: resolve(&font.info),
                log: resolve(&font.log),
                status: resolve(&font.status),
                preview: resolve(&font.preview),
                popup: resolve(&font.popup),
            },
            colors: ColorSet {
                light: config.colors.light.clone(),
                dark: config.colors.dark.clone(),
            },
        }
    }
}

impl PaneView {
    pub(crate) fn from_pane(pane: &Pane, active: bool, info_uses_two_lines: bool) -> Self {
        let rows = pane.rows();
        let (counts, state) = (counts_line(pane), state_line(pane));
        Self {
            path: hide_unprintable(pane.location().to_string()),
            cursor: (active && pane.cursor() < rows.len()).then_some(pane.cursor()),
            rows,
            marks: pane.mark_flags(),
            scroll_top: pane.scroll_top(),
            unwatched: pane.unwatched(),
            info: if info_uses_two_lines {
                vec![counts, state]
            } else {
                let parts: Vec<_> = [counts, state]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect();
                vec![parts.join(" | ")]
            },
            active,
        }
    }
}

impl RowView {
    // The `..` row, whose marker, size, and time columns and color describe the location itself.
    // It is not dimmed even in a hidden location: dimming marks the rows that hiding hidden
    // entries takes away, and this row always stays.
    pub(crate) fn parent(
        own: Option<&Entry>,
        size_format: SizeFormat,
        size_digits: usize,
        time_format: TimeFormat,
        colors: &ExtensionColors,
    ) -> Self {
        let (size, modified) = own.map_or_else(Default::default, |own| {
            size_and_modified(own, size_format, size_digits, time_format)
        });
        Self {
            kind: own.map_or(RowKind::File, |own| RowKind::from_entry_kind(own.kind)),
            name: "..".to_owned(),
            extension: String::new(),
            marker: own.map_or("", |own| own.kind.marker()),
            size,
            modified,
            hidden: false,
            extension_color: own.map_or_else(ExtensionColor::default, |own| {
                extension_color(own, &own.split_name().1, colors)
            }),
        }
    }

    pub(crate) fn from_entry(
        entry: &Entry,
        size_format: SizeFormat,
        size_digits: usize,
        time_format: TimeFormat,
        colors: &ExtensionColors,
    ) -> Self {
        let (name, extension) = entry.split_name();
        let extension_color = extension_color(entry, &extension, colors);
        let extension = if extension.is_empty() {
            extension
        } else {
            format!(".{}", hide_unprintable(extension))
        };
        let (size, modified) = size_and_modified(entry, size_format, size_digits, time_format);
        Self {
            kind: RowKind::from_entry_kind(entry.kind),
            name: hide_unprintable(name),
            extension,
            marker: entry.kind.marker(),
            size,
            modified,
            hidden: entry.hidden,
            extension_color,
        }
    }
}

impl RowKind {
    fn from_entry_kind(kind: EntryKind) -> Self {
        match kind {
            EntryKind::Dir => Self::Dir,
            EntryKind::File { executable: false } => Self::File,
            EntryKind::File { executable: true } => Self::Exec,
            EntryKind::Symlink { target: Some(_) } => Self::Link,
            EntryKind::Symlink { target: None } => Self::LinkBroken,
            EntryKind::Special(SpecialKind::Socket) => Self::Socket,
            EntryKind::Special(_) => Self::Special,
        }
    }
}

#[derive(Default)]
struct Tally {
    dirs: usize,
    files: usize,
    bytes: u64,
}

impl Tally {
    fn of<'a>(entries: impl Iterator<Item = &'a Entry>) -> Self {
        entries.fold(Self::default(), |mut tally, entry| {
            if entry.kind.is_dir_like() {
                tally.dirs += 1;
            } else {
                tally.files += 1;
                tally.bytes += entry.size;
            }
            tally
        })
    }
}

pub(crate) type ExtensionColors = BTreeMap<String, ExtensionColor>;

pub(crate) fn extension_colors(colors: &ColorsConfig) -> ExtensionColors {
    let mut merged = ExtensionColors::new();
    for (extension, &color) in &colors.light.extensions {
        merged.entry(extension.clone()).or_default().light = Some(color);
    }
    for (extension, &color) in &colors.dark.extensions {
        merged.entry(extension.clone()).or_default().dark = Some(color);
    }
    merged
}

fn extension_color(entry: &Entry, extension: &str, colors: &ExtensionColors) -> ExtensionColor {
    if RowKind::from_entry_kind(entry.kind) != RowKind::File {
        return ExtensionColor::default();
    }
    colors
        .get(&extension.to_ascii_lowercase())
        .copied()
        .unwrap_or_default()
}

fn size_and_modified(
    entry: &Entry,
    size_format: SizeFormat,
    size_digits: usize,
    time_format: TimeFormat,
) -> (String, String) {
    if entry.kind.is_broken_link() {
        return ("?".to_owned(), "?".to_owned());
    }
    let size = if entry.kind.is_dir_like() || entry.kind.is_special() {
        String::new()
    } else if entry
        .size
        .checked_ilog10()
        .map_or(1, |log| log as usize + 1)
        > size_digits
    {
        SizeFormat::Human.format(entry.size)
    } else {
        size_format.format(entry.size)
    };
    let modified = entry
        .modified
        .map(|t| time_format.format(t.local))
        .unwrap_or_default();
    (size, modified)
}

fn counts_line(pane: &Pane) -> String {
    let shown = kinds(&Tally::of(pane.listing().visible_entries()));
    let marked = Tally::of(pane.marked_entries());
    let marked_kinds = kinds(&marked);
    if marked_kinds.is_empty() {
        return shown;
    }
    let size = if marked.files > 0 {
        format!(" ({})", byte_count(marked.bytes))
    } else {
        String::new()
    };
    format!("{shown} | {marked_kinds} marked{size}")
}

fn kinds(tally: &Tally) -> String {
    let mut kinds = Vec::new();
    if tally.dirs > 0 {
        kinds.push(format!(
            "{} {}",
            tally.dirs,
            plural(tally.dirs, "dir", "dirs")
        ));
    }
    if tally.files > 0 {
        kinds.push(format!(
            "{} {}",
            tally.files,
            plural(tally.files, "file", "files")
        ));
    }
    kinds.join(" ")
}

fn state_line(pane: &Pane) -> String {
    let sort = pane.sort();
    let mut segments = Vec::new();
    // The direction has no label of its own, so it brings the key with it
    // even when the key is the default.
    if sort.key != SortSpec::default().key || sort.descending {
        let descending = if sort.descending { " descending" } else { "" };
        segments.push(format!("sort: {}{descending}", sort.key.name()));
    }
    if pane.show_hidden() {
        segments.push("hidden: shown".to_owned());
    }
    if let Some(filter) = pane.filter() {
        segments.push(format!("filter: {}", hide_unprintable(filter.to_string())));
    }
    segments.join(" | ")
}

pub(crate) fn status_line(pane: &Pane) -> String {
    if let Some(entry) = pane.cursor_entry() {
        let name = entry.name.to_string_lossy().into_owned();
        return entry_status(entry, name);
    }
    if !pane.has_parent() || pane.cursor() != 0 {
        return String::new();
    }
    match pane.listing().own() {
        Some(own) => entry_status(own, "..".to_owned()),
        None => "..".to_owned(),
    }
}

fn entry_status(entry: &Entry, mut name: String) -> String {
    match entry.kind {
        EntryKind::Symlink { target } => {
            if let Some(link_target) = &entry.link_target {
                let marker = target.map_or("", TargetKind::marker);
                name = format!("{name} -> {}{marker}", link_target.to_string_lossy());
            }
        }
        kind => name.push_str(kind.marker()),
    }
    let mut segments = vec![name, entry.permissions_text()];
    if entry.kind.is_broken_link() {
        segments.push("?".to_owned());
        segments.push("?".to_owned());
    } else {
        if !entry.kind.is_dir_like() && !entry.kind.is_special() {
            segments.push(byte_count(entry.size));
        }
        if let Some(modified) = entry.modified {
            segments.push(modified.local.to_string());
        }
    }
    hide_unprintable(segments.join(" | "))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::SystemTime;

    use super::*;
    use crate::config::Font;
    use crate::entry::{Directory, LocalDateTime, Permissions, Timestamp};
    use crate::filter::Filter;
    use crate::listing::{SortKey, SortSpec};
    use crate::location::Location;

    const TIME: &str = "2026/01/02 03:04:05";
    const RED: Color = Color::new(0xa0, 0x20, 0x20);
    const BLUE: Color = Color::new(0x20, 0x20, 0xa0);

    #[test]
    fn theme_auto_follows_the_os_color_scheme() {
        assert_eq!(theme(Theme::Auto, None), Theme::Auto);
        assert_eq!(theme(Theme::Auto, Some(ColorScheme::Light)), Theme::Light);
        assert_eq!(theme(Theme::Auto, Some(ColorScheme::Dark)), Theme::Dark);
    }

    #[test]
    fn explicit_theme_ignores_the_os_color_scheme() {
        assert_eq!(theme(Theme::Light, Some(ColorScheme::Dark)), Theme::Light);
        assert_eq!(theme(Theme::Dark, Some(ColorScheme::Light)), Theme::Dark);
    }

    #[test]
    fn each_area_takes_its_own_font_family() {
        let mut config = Config::default_for(Os::Linux);
        let font = &mut config.font;
        for (area, family) in [
            (&mut font.path, "path"),
            (&mut font.filelist, "filelist"),
            (&mut font.info, "info"),
            (&mut font.log, "log"),
            (&mut font.status, "status"),
            (&mut font.preview, "preview"),
            (&mut font.popup, "popup"),
        ] {
            *area = Font {
                family: Some(family.to_owned()),
                size: None,
            };
        }

        let fonts = Style::from_config(&config, Os::Linux, None).fonts;

        assert_eq!(
            [
                fonts.path.family,
                fonts.filelist.family,
                fonts.info.family,
                fonts.log.family,
                fonts.status.family,
                fonts.preview.family,
                fonts.popup.family,
            ],
            [
                "path", "filelist", "info", "log", "status", "preview", "popup"
            ]
        );
    }

    #[test]
    fn areas_without_a_family_take_the_monospace_family_of_the_os() {
        let config = Config::default_for(Os::Windows);

        let fonts = Style::from_config(&config, Os::Windows, None).fonts;

        let expected = monospace_family(Os::Windows);
        for area in [
            fonts.path,
            fonts.filelist,
            fonts.info,
            fonts.log,
            fonts.status,
            fonts.preview,
            fonts.popup,
        ] {
            assert_eq!(area.family, expected);
        }
    }

    #[test]
    fn counts_take_links_to_directories_as_dirs_and_everything_else_as_files() {
        let entries = vec![
            dir("d"),
            link("to_dir", Some(TargetKind::Dir)),
            file("f"),
            link("broken", None),
            special("fifo", SpecialKind::Fifo),
        ];

        assert_eq!(counts(entries, &[]), "2 dirs 3 files");
    }

    #[test]
    fn counts_leave_out_the_entries_that_are_not_shown() {
        let hidden = Entry {
            hidden: true,
            ..file(".h")
        };

        assert_eq!(counts(vec![dir("d"), hidden], &[".h"]), "1 dir");
    }

    #[test]
    fn one_line_of_info_has_no_separator_next_to_an_empty_part() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(None, Vec::new()));
        assert_eq!(PaneView::from_pane(&pane, true, false).info, [""]);

        pane.set_show_hidden(true);
        assert_eq!(
            PaneView::from_pane(&pane, true, false).info,
            ["hidden: shown"]
        );
    }

    #[test]
    fn marks_are_singular_for_one_and_total_the_sizes_of_the_files_only() {
        let entries = vec![
            Entry {
                size: 4096,
                ..dir("d")
            },
            Entry {
                size: 1,
                ..file("f")
            },
        ];

        assert_eq!(
            counts(entries, &["d", "f"]),
            "1 dir 1 file | 1 dir 1 file marked (1 byte)"
        );
    }

    #[test]
    fn marks_leave_out_a_kind_with_none_marked() {
        let entries = vec![
            dir("d"),
            dir("e"),
            Entry {
                size: 10,
                ..file("a")
            },
            Entry {
                size: 5,
                ..file("b")
            },
        ];

        assert_eq!(
            counts(entries, &["a", "b"]),
            "2 dirs 2 files | 2 files marked (15 bytes)"
        );
    }

    #[test]
    fn marks_without_a_file_have_no_size() {
        let entries = vec![dir("d"), link("to_dir", Some(TargetKind::Dir)), file("f")];

        assert_eq!(
            counts(entries, &["d", "to_dir"]),
            "2 dirs 1 file | 2 dirs marked"
        );
    }

    #[test]
    fn marks_show_the_size_of_a_file_even_when_it_is_zero() {
        assert_eq!(
            counts(vec![link("broken", None)], &["broken"]),
            "1 file | 1 file marked (0 bytes)"
        );
    }

    #[test]
    fn state_leaves_out_the_default_sort_but_names_the_key_of_a_descending_one() {
        for (key, descending, expected) in [
            (SortKey::Name, false, ""),
            (SortKey::Name, true, "sort: name descending"),
            (SortKey::Size, false, "sort: size"),
        ] {
            let mut pane = Pane::new(Location::new(PathBuf::from("/")));
            pane.set_directory(directory(None, vec![]));
            pane.set_sort(SortSpec {
                key,
                descending,
                ..SortSpec::default()
            });

            assert_eq!(PaneView::from_pane(&pane, true, true).info[1], expected);
        }
    }

    #[test]
    fn state_marks_a_descending_sort_and_ends_with_the_filter() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(None, vec![]));
        pane.set_filter(Filter::parse("*.txt").unwrap());
        pane.set_sort(SortSpec {
            key: SortKey::Size,
            descending: true,
            ..SortSpec::default()
        });
        pane.set_show_hidden(true);

        assert_eq!(
            PaneView::from_pane(&pane, true, true).info[1],
            "sort: size descending | hidden: shown | filter: *.txt"
        );
    }

    #[test]
    fn cursor_is_none_for_an_active_pane_with_no_rows() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(None, vec![]));

        assert_eq!(PaneView::from_pane(&pane, true, false).cursor, None);
    }

    #[test]
    fn parent_row_takes_its_columns_and_kind_from_the_own_entry() {
        let own_dir = Entry {
            modified: Some(timestamp()),
            ..dir("user")
        };
        let row = RowView::parent(
            Some(&own_dir),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &no_colors(),
        );
        assert_eq!(
            (
                row.marker,
                row.size.as_str(),
                row.modified.as_str(),
                row.kind
            ),
            ("/", "", TIME, RowKind::Dir)
        );

        let own_file = Entry {
            size: 1234,
            ..file("a.zip")
        };
        let row = RowView::parent(
            Some(&own_file),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &zip_colors(),
        );
        assert_eq!(
            (row.marker, row.size.as_str(), row.extension_color.light),
            ("", "1234", Some(RED))
        );

        let own_link = link("tmp", Some(TargetKind::Dir));
        let row = RowView::parent(
            Some(&own_link),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &no_colors(),
        );
        assert_eq!((row.marker, row.kind), ("@", RowKind::Link));
    }

    #[test]
    fn parent_row_without_an_own_entry_is_blank() {
        let row = RowView::parent(
            None,
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &no_colors(),
        );

        assert_eq!(
            (
                row.marker,
                row.size.as_str(),
                row.modified.as_str(),
                row.kind
            ),
            ("", "", "", RowKind::File)
        );
    }

    #[test]
    fn extension_column_has_a_leading_dot_or_is_empty() {
        let row = RowView::from_entry(
            &file("a.tar.gz"),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &no_colors(),
        );
        assert_eq!(
            (row.name.as_str(), row.extension.as_str()),
            ("a.tar", ".gz")
        );

        let row = RowView::from_entry(
            &file("noext"),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &no_colors(),
        );
        assert_eq!(row.extension, "");
    }

    #[test]
    fn file_rows_take_the_extension_color_whatever_its_case() {
        for name in ["a.zip", "b.ZIP", "c.Zip"] {
            let row = RowView::from_entry(
                &file(name),
                SizeFormat::Plain,
                12,
                TimeFormat::default(),
                &zip_colors(),
            );
            assert_eq!(row.extension_color.light, Some(RED), "{name}");
        }
        let row = RowView::from_entry(
            &file("zip"),
            SizeFormat::Plain,
            12,
            TimeFormat::default(),
            &zip_colors(),
        );
        assert_eq!(row.extension_color, ExtensionColor::default());
    }

    #[test]
    fn rows_of_other_kinds_keep_their_kind_color() {
        let entries = [
            Entry {
                kind: EntryKind::File { executable: true },
                ..file("x.zip")
            },
            dir("d.zip"),
            link("l.zip", Some(TargetKind::File { executable: false })),
            link("b.zip", None),
            special("p.zip", SpecialKind::Fifo),
        ];
        for entry in entries {
            let row = RowView::from_entry(
                &entry,
                SizeFormat::Plain,
                12,
                TimeFormat::default(),
                &zip_colors(),
            );
            assert_eq!(
                row.extension_color,
                ExtensionColor::default(),
                "{:?}",
                entry.name
            );
        }
    }

    #[test]
    fn an_extension_colors_only_the_themes_that_set_it() {
        let mut config = Config::default_for(Os::Linux);
        config.colors.light.extensions.insert("zip".to_owned(), RED);
        config.colors.dark.extensions.insert("png".to_owned(), BLUE);

        let colors = extension_colors(&config.colors);

        let color = |name| {
            RowView::from_entry(
                &file(name),
                SizeFormat::Plain,
                12,
                TimeFormat::default(),
                &colors,
            )
            .extension_color
        };
        assert_eq!(
            color("a.zip"),
            ExtensionColor {
                light: Some(RED),
                dark: None
            }
        );
        assert_eq!(
            color("a.png"),
            ExtensionColor {
                light: None,
                dark: Some(BLUE)
            }
        );
    }

    #[test]
    fn row_kind_colors_links_as_links_and_devices_as_special() {
        let cases = [
            (EntryKind::File { executable: false }, RowKind::File),
            (EntryKind::File { executable: true }, RowKind::Exec),
            (link_kind(Some(TargetKind::Dir)), RowKind::Link),
            (
                link_kind(Some(TargetKind::File { executable: false })),
                RowKind::Link,
            ),
            (link_kind(None), RowKind::LinkBroken),
            (
                EntryKind::Special(SpecialKind::CharDevice),
                RowKind::Special,
            ),
            (EntryKind::Special(SpecialKind::Socket), RowKind::Socket),
        ];
        for (kind, expected) in cases {
            assert_eq!(RowKind::from_entry_kind(kind), expected, "{kind:?}");
        }
    }

    #[test]
    fn size_column_is_blank_for_dir_likes_and_special_files() {
        let cases = [
            (dir("d"), ""),
            (link("to_dir", Some(TargetKind::Dir)), ""),
            (special("fifo", SpecialKind::Fifo), ""),
            (file("empty"), "0"),
            (
                Entry {
                    size: 42,
                    ..link("to_file", Some(TargetKind::File { executable: false }))
                },
                "42",
            ),
        ];
        for (entry, expected) in cases {
            let (size, _) = size_and_modified(&entry, SizeFormat::Plain, 12, TimeFormat::default());
            assert_eq!(size, expected, "{:?}", entry.name);
        }
    }

    #[test]
    fn broken_link_has_unknown_size_and_time() {
        let broken = Entry {
            modified: Some(timestamp()),
            ..link("broken", None)
        };

        assert_eq!(
            size_and_modified(&broken, SizeFormat::Plain, 12, TimeFormat::default()),
            ("?".to_owned(), "?".to_owned())
        );
    }

    #[test]
    fn a_size_with_more_digits_than_the_column_is_human_readable() {
        let size = |bytes, format| {
            let entry = Entry {
                size: bytes,
                ..file("a")
            };
            size_and_modified(&entry, format, 5, TimeFormat::default()).0
        };

        assert_eq!(size(99_999, SizeFormat::Plain), "99999");
        assert_eq!(size(100_000, SizeFormat::Plain), "98K");
        assert_eq!(size(99_999, SizeFormat::Comma), "99,999");
        assert_eq!(size(100_000, SizeFormat::Comma), "98K");
    }

    #[test]
    fn status_line_at_a_root_with_no_entries_is_empty() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(None, vec![]));

        assert_eq!(status_line(&pane), "");
    }

    #[test]
    fn status_line_on_the_parent_row_describes_the_own_entry() {
        let own = Entry {
            modified: Some(timestamp()),
            permissions: Some(Permissions::Mode(0o755)),
            ..dir("user")
        };
        let mut pane = Pane::new(Location::new(PathBuf::from("/home/user")));
        pane.set_directory(directory(Some(own), vec![file("a")]));

        assert_eq!(status_line(&pane), format!("../ | drwxr-xr-x | {TIME}"));
    }

    #[test]
    fn status_line_on_the_parent_row_without_an_own_entry_is_the_bare_name() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/home/user")));
        pane.set_directory(directory(None, vec![file("a")]));

        assert_eq!(status_line(&pane), "..");
    }

    #[test]
    fn entry_status_of_a_file_lists_permissions_size_and_time() {
        let entry = Entry {
            size: 1234,
            modified: Some(timestamp()),
            permissions: Some(Permissions::Mode(0o644)),
            ..file("a")
        };

        assert_eq!(
            status(&entry),
            format!("a | -rw-r--r-- | 1,234 bytes | {TIME}")
        );
    }

    #[test]
    fn entry_status_appends_the_marker_to_the_name() {
        assert_eq!(status(&dir("sub")), "sub/ | d?????????");
    }

    #[test]
    fn entry_status_of_a_link_shows_the_target_with_its_marker() {
        let entry = Entry {
            link_target: Some(OsString::from("sub")),
            ..link("to_dir", Some(TargetKind::Dir))
        };

        assert_eq!(status(&entry), "to_dir -> sub/ | l?????????");
    }

    #[test]
    fn entry_status_has_no_size_for_a_special_file_but_has_one_for_a_link_to_it() {
        assert_eq!(
            status(&special("fifo", SpecialKind::Fifo)),
            "fifo| | p?????????"
        );
        let entry = Entry {
            link_target: Some(OsString::from("fifo")),
            ..link("to_fifo", Some(TargetKind::Special(SpecialKind::Fifo)))
        };
        assert_eq!(status(&entry), "to_fifo -> fifo| | l????????? | 0 bytes");
    }

    #[test]
    fn entry_status_of_a_broken_link_has_unknown_size_and_time() {
        let entry = Entry {
            modified: Some(timestamp()),
            link_target: Some(OsString::from("missing")),
            ..link("broken", None)
        };

        assert_eq!(status(&entry), "broken -> missing | l????????? | ? | ?");
    }

    #[test]
    fn entry_status_of_a_link_with_an_unknown_target_path_is_the_bare_name() {
        let entry = link("in_archive", Some(TargetKind::File { executable: false }));

        assert_eq!(status(&entry), "in_archive | l????????? | 0 bytes");
    }

    fn counts(entries: Vec<Entry>, marked: &[&str]) -> String {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(None, entries));
        pane.add_marks(marked.iter().map(OsString::from));
        PaneView::from_pane(&pane, true, true).info.swap_remove(0)
    }

    fn theme(theme: Theme, scheme: Option<ColorScheme>) -> Theme {
        let mut config = Config::default_for(Os::Linux);
        config.colors.theme = theme;
        Style::from_config(&config, Os::Linux, scheme).theme
    }

    fn no_colors() -> ExtensionColors {
        ExtensionColors::new()
    }

    fn zip_colors() -> ExtensionColors {
        ExtensionColors::from([(
            "zip".to_owned(),
            ExtensionColor {
                light: Some(RED),
                dark: None,
            },
        )])
    }

    fn status(entry: &Entry) -> String {
        entry_status(entry, entry.name.to_string_lossy().into_owned())
    }

    fn directory(own: Option<Entry>, entries: Vec<Entry>) -> Directory {
        Directory { own, entries }
    }

    fn file(name: &str) -> Entry {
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

    fn dir(name: &str) -> Entry {
        Entry {
            kind: EntryKind::Dir,
            ..file(name)
        }
    }

    fn special(name: &str, kind: SpecialKind) -> Entry {
        Entry {
            kind: EntryKind::Special(kind),
            ..file(name)
        }
    }

    fn link(name: &str, target: Option<TargetKind>) -> Entry {
        Entry {
            kind: link_kind(target),
            ..file(name)
        }
    }

    fn link_kind(target: Option<TargetKind>) -> EntryKind {
        EntryKind::Symlink { target }
    }

    fn timestamp() -> Timestamp {
        Timestamp {
            at: SystemTime::UNIX_EPOCH,
            local: LocalDateTime {
                year: 2026,
                month: 1,
                day: 2,
                hour: 3,
                minute: 4,
                second: 5,
            },
        }
    }
}
