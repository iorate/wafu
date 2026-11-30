use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;

use crate::config::{SearchMatch, SizeFormat, TimeFormat};
use crate::entry::{Directory, Entry, EntryKind};
use crate::error::IoError;
use crate::filter::Filter;
use crate::history::{History, Step};
use crate::listing::{Listing, SortSpec};
use crate::location::{Location, Passwords};
use crate::path::drive_letter;
use crate::text::{nfc, same_name};
use crate::view::{ExtensionColors, RowView};

/// A unique number for an asynchronous request, used to discard stale replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

/// One of the two panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    location: Location,
    listing: Listing,
    cursor: usize,
    scroll_top: usize,
    viewport_rows: usize,
    sort: SortSpec,
    show_hidden: bool,
    filter: Option<Filter>,
    // Kept by name so that marks survive a reload.
    marks: HashSet<OsString>,
    pending_cursor: Option<OsString>,
    loading: Option<InFlight>,
    // A change was reported while a read was in flight; read again when it finishes.
    reload_pending: bool,
    history: History,
    // The last place visited on each drive, by letter. Not saved.
    drive_memory: HashMap<char, PathBuf>,
    // Those of the archive levels of the location.
    archive_passwords: Passwords,
    size_format: SizeFormat,
    size_digits: usize,
    time_format: TimeFormat,
    extension_colors: ExtensionColors,
    rows: Arc<[RowView]>,
    mark_flags: Arc<[bool]>,
}

/// A read the pane is waiting for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InFlight {
    /// The I/O layer is finding an existing directory at `path`, or above it
    /// when `climb` is set. `failed` is the read error that led here, if any.
    Resolve {
        request: RequestId,
        path: PathBuf,
        climb: bool,
        failed: Option<IoError>,
    },
    /// A move to `target`. The pane keeps showing its current place until the
    /// listing arrives, and takes `passwords` for the target's archive levels
    /// then. `fallback` is set when the move is a search for somewhere to be,
    /// after the pane's place failed or when it has none.
    Navigate {
        request: RequestId,
        target: Location,
        cursor: Option<OsString>,
        history: HistoryMove,
        passwords: Passwords,
        fallback: bool,
        watch_failed: Option<IoError>,
    },
    /// A re-read of the current place, with `passwords`, which become the
    /// pane's when the listing arrives.
    Refresh {
        request: RequestId,
        passwords: Passwords,
    },
    /// The I/O layer is listing the drives. `purpose` is what to do with the
    /// list once it arrives.
    Drives {
        request: RequestId,
        purpose: DrivePurpose,
    },
    /// The OS's directory dialog is open, and the pane moves to the directory
    /// picked in it.
    Browse { request: RequestId },
}

impl InFlight {
    #[must_use]
    pub fn request(&self) -> RequestId {
        match self {
            Self::Resolve { request, .. }
            | Self::Navigate { request, .. }
            | Self::Refresh { request, .. }
            | Self::Drives { request, .. }
            | Self::Browse { request } => *request,
        }
    }
}

/// What the drive list is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrivePurpose {
    Show,
    Prev,
    Next,
}

/// Entries of one location that a command acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Targets {
    pub location: Location,
    pub entries: Vec<Entry>,
}

/// How a move is recorded in the history once it succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryMove {
    /// A new visit, dropping anything after the current position.
    Visit,
    /// Moving to `pos` within the history. With a `step`, as `go_back`
    /// and `go_forward` move, a place that cannot be read is skipped for
    /// the next one in that direction.
    Position { pos: usize, step: Option<Step> },
}

impl Pane {
    #[must_use]
    pub fn new(location: Location) -> Self {
        Self {
            location,
            listing: Listing::default(),
            cursor: 0,
            scroll_top: 0,
            viewport_rows: 1,
            sort: SortSpec::default(),
            show_hidden: false,
            filter: None,
            marks: HashSet::new(),
            pending_cursor: None,
            loading: None,
            reload_pending: false,
            history: History::new(),
            drive_memory: HashMap::new(),
            archive_passwords: Passwords::default(),
            size_format: SizeFormat::Plain,
            size_digits: 9,
            time_format: TimeFormat::default(),
            extension_colors: ExtensionColors::new(),
            rows: Arc::from([]),
            mark_flags: Arc::from([]),
        }
    }

    #[must_use]
    pub fn location(&self) -> &Location {
        &self.location
    }

    #[must_use]
    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    /// Index into the rows, where row 0 is `..` when the location has a parent.
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    #[must_use]
    pub fn scroll_top(&self) -> usize {
        self.scroll_top
    }

    #[must_use]
    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    #[must_use]
    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    #[must_use]
    pub fn filter(&self) -> Option<&Filter> {
        self.filter.as_ref()
    }

    #[must_use]
    pub fn history(&self) -> &History {
        &self.history
    }

    #[must_use]
    pub fn drive_memory(&self) -> &HashMap<char, PathBuf> {
        &self.drive_memory
    }

    #[must_use]
    pub fn has_parent(&self) -> bool {
        self.location.has_parent()
    }

    #[must_use]
    pub fn row_count(&self) -> usize {
        usize::from(self.has_parent()) + self.listing.visible_len()
    }

    /// The entry on a row, or `None` for the `..` row.
    #[must_use]
    pub fn entry_at(&self, row: usize) -> Option<&Entry> {
        if self.has_parent() {
            row.checked_sub(1)
                .and_then(|index| self.listing.visible_entry(index))
        } else {
            self.listing.visible_entry(row)
        }
    }

    #[must_use]
    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.entry_at(self.cursor)
    }

    /// The rows to display, including `..`. Rebuilt only when the listing changes,
    /// so that rendering after a cursor move costs nothing per row.
    #[must_use]
    pub fn rows(&self) -> Arc<[RowView]> {
        Arc::clone(&self.rows)
    }

    /// Whether each row is marked. Rebuilt only when the marks or the rows change.
    #[must_use]
    pub fn mark_flags(&self) -> Arc<[bool]> {
        Arc::clone(&self.mark_flags)
    }

    #[must_use]
    pub fn is_marked(&self, name: &OsStr) -> bool {
        self.marks.contains(name)
    }

    /// The marked entries in display order.
    pub fn marked_entries(&self) -> impl Iterator<Item = &Entry> {
        self.listing
            .visible_entries()
            .filter(|entry| self.is_marked(&entry.name))
    }

    /// The number of marked entries and their total size, excluding directories.
    #[must_use]
    pub fn marked_summary(&self) -> (usize, u64) {
        self.marked_entries().fold((0, 0), |(count, size), entry| {
            let own = if entry.kind.is_dir_like() {
                0
            } else {
                entry.size
            };
            (count + 1, size + own)
        })
    }

    /// The cursor row as an entry of a location: the entry under the cursor
    /// in this location, or, on the `..` row, the location itself in its
    /// parent.
    #[must_use]
    pub fn cursor_target(&self) -> Option<(Location, Entry)> {
        match self.cursor_entry() {
            Some(entry) => Some((self.location.clone(), entry.clone())),
            None => Some((self.location.parent()?, self.own_entry())),
        }
    }

    /// What a command acts on: the marked entries, or the cursor row.
    #[must_use]
    pub fn targets(&self) -> Option<Targets> {
        if !self.marks.is_empty() {
            return Some(Targets {
                location: self.location.clone(),
                entries: self.marked_entries().cloned().collect(),
            });
        }
        self.cursor_target().map(|(location, entry)| Targets {
            location,
            entries: vec![entry],
        })
    }

    /// Replaces the location and empties the listing until the new one arrives.
    /// Marks belong to the old location and are dropped; the filter stays.
    pub fn set_location(&mut self, location: Location, pending_cursor: Option<OsString>) {
        self.location = location;
        self.pending_cursor = pending_cursor;
        self.listing = Listing::default();
        self.cursor = 0;
        self.scroll_top = 0;
        self.marks.clear();
        self.rebuild_rows();
    }

    /// Installs a freshly read listing. The cursor follows the pending name if
    /// any, else the entry it was on, else it stays on the same row.
    pub fn set_directory(&mut self, directory: Directory) {
        let follow = self
            .pending_cursor
            .take()
            .or_else(|| self.cursor_entry().map(|entry| entry.name.clone()));
        self.listing = Listing::new(directory, self.sort, self.show_hidden, self.filter.as_ref());
        self.after_listing_change(follow);
    }

    pub fn set_sort(&mut self, sort: SortSpec) {
        self.sort = sort;
        self.refresh_view();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        // So that entries the user can no longer see are never acted on.
        self.marks.clear();
        self.refresh_view();
    }

    /// Sets the hidden-file display without touching the marks, as when
    /// restoring the saved state.
    pub fn set_show_hidden(&mut self, show_hidden: bool) {
        self.show_hidden = show_hidden;
        self.refresh_view();
    }

    pub fn restore_history(&mut self, history: History) {
        self.history = history;
    }

    /// Returns `false` when the filter is unchanged, in which case nothing happens.
    pub fn set_filter(&mut self, filter: Option<Filter>) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        // So that entries the user can no longer see are never acted on.
        self.marks.clear();
        self.refresh_view();
        true
    }

    pub fn set_viewport_rows(&mut self, rows: usize) {
        let cursor_was_visible = self.cursor_is_visible();
        self.viewport_rows = rows.max(1);
        self.scroll_top = self.scroll_top.min(self.max_scroll_top());
        if cursor_was_visible {
            self.ensure_cursor_visible();
        }
    }

    pub fn set_cursor(&mut self, row: usize) {
        if row < self.row_count() {
            self.cursor = row;
            self.ensure_cursor_visible();
        }
    }

    /// Moves the cursor and the view back to a position taken earlier, clamped
    /// to the current rows.
    pub fn restore_position(&mut self, cursor: usize, scroll_top: usize) {
        self.cursor = cursor.min(self.row_count().saturating_sub(1));
        self.scroll_top = scroll_top.min(self.max_scroll_top());
        self.ensure_cursor_visible();
    }

    pub fn cursor_up(&mut self) {
        let count = self.row_count();
        if count == 0 {
            return;
        }
        self.cursor = if self.cursor == 0 {
            count - 1
        } else {
            self.cursor - 1
        };
        self.ensure_cursor_visible();
    }

    pub fn cursor_down(&mut self) {
        let count = self.row_count();
        if count == 0 {
            return;
        }
        self.cursor = if self.cursor + 1 >= count {
            0
        } else {
            self.cursor + 1
        };
        self.ensure_cursor_visible();
    }

    pub fn cursor_page_up(&mut self) {
        self.scroll_top = self.scroll_top.saturating_sub(self.viewport_rows);
        self.cursor = self.cursor.saturating_sub(self.viewport_rows);
        self.ensure_cursor_visible();
    }

    pub fn cursor_page_down(&mut self) {
        let count = self.row_count();
        self.scroll_top = (self.scroll_top + self.viewport_rows).min(self.max_scroll_top());
        self.cursor = (self.cursor + self.viewport_rows).min(count.saturating_sub(1));
        self.ensure_cursor_visible();
    }

    pub fn cursor_top(&mut self) {
        self.cursor = 0;
        self.ensure_cursor_visible();
    }

    pub fn cursor_bottom(&mut self) {
        self.cursor = self.row_count().saturating_sub(1);
        self.ensure_cursor_visible();
    }

    /// Scrolls the view without moving the cursor.
    pub fn scroll_by(&mut self, rows: i32) {
        let top = i64::try_from(self.scroll_top).unwrap_or(i64::MAX) + i64::from(rows);
        self.scroll_to(usize::try_from(top).unwrap_or(0));
    }

    /// Puts `top` at the first visible row, clamped, without moving the cursor.
    pub fn scroll_to(&mut self, top: usize) {
        self.scroll_top = top.min(self.max_scroll_top());
    }

    pub fn ensure_cursor_visible(&mut self) {
        if self.cursor < self.scroll_top {
            self.scroll_top = self.cursor;
        } else if self.cursor >= self.scroll_top + self.viewport_rows {
            self.scroll_top = self.cursor + 1 - self.viewport_rows;
        }
    }

    /// Toggles the mark on the cursor row and moves down, stopping at the end.
    pub fn mark_down(&mut self) {
        self.toggle_mark_at(self.cursor);
        if self.cursor + 1 < self.row_count() {
            self.cursor += 1;
        }
        self.ensure_cursor_visible();
    }

    /// Toggles the mark on the cursor row and moves up, stopping at the top.
    pub fn mark_up(&mut self) {
        self.toggle_mark_at(self.cursor);
        self.cursor = self.cursor.saturating_sub(1);
        self.ensure_cursor_visible();
    }

    /// Marks from the nearest mark above the cursor down to the cursor.
    pub fn mark_range_above(&mut self) {
        let Some(start) = (0..self.cursor).rev().find(|&row| self.row_is_marked(row)) else {
            return;
        };
        self.mark_rows(start..=self.cursor);
    }

    /// Marks from the cursor down to the nearest mark below it.
    pub fn mark_range_below(&mut self) {
        let Some(end) = (self.cursor + 1..self.row_count()).find(|&row| self.row_is_marked(row))
        else {
            return;
        };
        self.mark_rows(self.cursor..=end);
    }

    pub fn invert_marks(&mut self, include_dirs: bool) {
        for entry in self.listing.visible_entries() {
            if (include_dirs || !entry.kind.is_dir_like()) && !self.marks.remove(&entry.name) {
                self.marks.insert(entry.name.clone());
            }
        }
        self.rebuild_mark_flags();
    }

    /// Adds marks on the visible files matching the filter.
    pub fn mark_matching(&mut self, filter: &Filter) {
        for entry in self.listing.visible_entries() {
            if !entry.kind.is_dir_like() && filter.matches(&entry.name) {
                self.marks.insert(entry.name.clone());
            }
        }
        self.rebuild_mark_flags();
    }

    /// Adds marks on the named entries, keeping the marks already there.
    pub fn add_marks(&mut self, names: impl IntoIterator<Item = OsString>) {
        self.marks.extend(names);
        self.rebuild_mark_flags();
    }

    /// Moves to the next marked row, wrapping around.
    pub fn cursor_next_mark(&mut self) {
        if let Some(row) = self.find_row_from(self.cursor + 1, Self::row_is_marked) {
            self.cursor = row;
            self.ensure_cursor_visible();
        }
    }

    /// Moves to the previous marked row, wrapping around.
    pub fn cursor_prev_mark(&mut self) {
        let start = self
            .cursor
            .checked_sub(1)
            .unwrap_or(self.row_count().saturating_sub(1));
        if let Some(row) = self.find_row_backward_from(start, Self::row_is_marked) {
            self.cursor = row;
            self.ensure_cursor_visible();
        }
    }

    pub fn clear_marks(&mut self) {
        self.marks.clear();
        self.rebuild_mark_flags();
    }

    /// Removes the mark on one entry, as an operation does once it succeeds.
    pub fn unmark(&mut self, name: &OsStr) {
        if self.marks.remove(name) {
            self.rebuild_mark_flags();
        }
    }

    /// Moves to the next row whose name starts with the character, wrapping around.
    pub fn jump_to(&mut self, c: char) {
        let prefix = nfc(&c.to_string()).to_lowercase();
        if let Some(row) = self.find_row_from(self.cursor + 1, |pane, row| {
            pane.row_starts_with(row, &prefix)
        }) {
            self.cursor = row;
            self.ensure_cursor_visible();
        }
    }

    /// Moves to the first row whose name contains the query, or with
    /// `SearchMatch::Start` starts with it. Returns whether one exists.
    pub fn search_first(&mut self, query: &str, matching: SearchMatch) -> bool {
        self.search_from(0, query, matching, true)
    }

    pub fn search_next(&mut self, query: &str, matching: SearchMatch) -> bool {
        self.search_from(self.cursor + 1, query, matching, true)
    }

    pub fn search_prev(&mut self, query: &str, matching: SearchMatch) -> bool {
        let start = self
            .cursor
            .checked_sub(1)
            .unwrap_or(self.row_count().saturating_sub(1));
        self.search_from(start, query, matching, false)
    }

    pub(crate) fn set_size_format(&mut self, format: SizeFormat) {
        if self.size_format != format {
            self.size_format = format;
            self.rebuild_rows();
        }
    }

    pub(crate) fn set_size_digits(&mut self, digits: usize) {
        if self.size_digits != digits {
            self.size_digits = digits;
            self.rebuild_rows();
        }
    }

    pub(crate) fn set_time_format(&mut self, format: TimeFormat) {
        if self.time_format != format {
            self.time_format = format;
            self.rebuild_rows();
        }
    }

    pub(crate) fn set_extension_colors(&mut self, colors: ExtensionColors) {
        if self.extension_colors != colors {
            self.extension_colors = colors;
            self.rebuild_rows();
        }
    }

    pub(crate) fn set_max_history(&mut self, max_items: usize) {
        let len = self.history.items().len();
        self.history.set_max_items(max_items);
        let dropped = len - self.history.items().len();
        // A move within the history that is still loading holds a position
        // from before the oldest places were dropped.
        if let Some(InFlight::Navigate { history, .. }) = &mut self.loading
            && let HistoryMove::Position { pos, step } = *history
        {
            *history =
                pos.checked_sub(dropped)
                    .map_or(HistoryMove::Visit, |pos| HistoryMove::Position {
                        pos,
                        step,
                    });
        }
    }

    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
    }

    pub(crate) fn archive_passwords(&self) -> &Passwords {
        &self.archive_passwords
    }

    pub(crate) fn set_archive_password(&mut self, level: usize, password: Option<String>) {
        self.archive_passwords.set(level, password);
    }

    pub(crate) fn set_archive_passwords(&mut self, passwords: Passwords) {
        self.archive_passwords = passwords;
    }

    pub(crate) fn loading(&self) -> Option<&InFlight> {
        self.loading.as_ref()
    }

    pub(crate) fn loading_mut(&mut self) -> Option<&mut InFlight> {
        self.loading.as_mut()
    }

    pub(crate) fn set_loading(&mut self, in_flight: Option<InFlight>) {
        self.loading = in_flight;
    }

    pub(crate) fn set_pending_cursor(&mut self, name: Option<OsString>) {
        self.pending_cursor = name;
    }

    pub(crate) fn take_loading(&mut self) -> Option<InFlight> {
        self.loading.take()
    }

    // Moves to a place whose listing has arrived. Everything that must stay in
    // step with the location changes here and nowhere else.
    pub(crate) fn enter(
        &mut self,
        target: Location,
        cursor: Option<OsString>,
        directory: Directory,
        history: HistoryMove,
        passwords: Passwords,
    ) {
        // Places inside an archive are neither remembered nor recorded.
        if !target.in_archive() {
            if let Some(letter) = drive_letter(&target.base) {
                self.drive_memory.insert(letter, target.base.clone());
            }
            match history {
                HistoryMove::Visit => self.history.visit(target.base.clone()),
                HistoryMove::Position { pos, .. } => self.history.set_pos(pos),
            }
        }
        self.set_location(target, cursor);
        self.archive_passwords = passwords;
        self.set_directory(directory);
    }

    pub(crate) fn reload_pending(&self) -> bool {
        self.reload_pending
    }

    pub(crate) fn set_reload_pending(&mut self, pending: bool) {
        self.reload_pending = pending;
    }

    fn search_from(
        &mut self,
        start: usize,
        query: &str,
        matching: SearchMatch,
        forward: bool,
    ) -> bool {
        let query = nfc(query).to_lowercase();
        let matches = |pane: &Self, row| match matching {
            SearchMatch::Anywhere => pane.row_contains(row, &query),
            SearchMatch::Start => pane.row_starts_with(row, &query),
        };
        let found = if forward {
            self.find_row_from(start, matches)
        } else {
            self.find_row_backward_from(start, matches)
        };
        if let Some(row) = found {
            self.cursor = row;
            self.ensure_cursor_visible();
        }
        found.is_some()
    }

    fn find_row_from(&self, start: usize, pred: impl Fn(&Self, usize) -> bool) -> Option<usize> {
        let count = self.row_count();
        if count == 0 {
            return None;
        }
        (0..count)
            .map(|offset| (start + offset) % count)
            .find(|&row| pred(self, row))
    }

    fn find_row_backward_from(
        &self,
        start: usize,
        pred: impl Fn(&Self, usize) -> bool,
    ) -> Option<usize> {
        let count = self.row_count();
        if count == 0 {
            return None;
        }
        (0..count)
            .map(|offset| (start + count - offset) % count)
            .find(|&row| pred(self, row))
    }

    // The read may come without the location's own entry (its metadata could
    // not be read), and the `..` row still has to stand for the location.
    fn own_entry(&self) -> Entry {
        if let Some(own) = self.listing.own() {
            return own.clone();
        }
        let is_archive_file = self
            .location
            .archive
            .as_ref()
            .is_some_and(|archive| archive.inner.is_empty());
        Entry {
            name: self.location.leaf_name().unwrap_or_default(),
            kind: if is_archive_file {
                EntryKind::File { executable: false }
            } else {
                EntryKind::Dir
            },
            size: 0,
            modified: None,
            hidden: false,
            permissions: None,
            link_target: None,
        }
    }

    fn row_is_marked(&self, row: usize) -> bool {
        self.entry_at(row)
            .is_some_and(|entry| self.is_marked(&entry.name))
    }

    fn row_starts_with(&self, row: usize, lower_prefix: &str) -> bool {
        self.entry_at(row)
            .is_some_and(|entry| name_starts_with(&entry.name, lower_prefix))
    }

    fn row_contains(&self, row: usize, lower_text: &str) -> bool {
        self.entry_at(row)
            .is_some_and(|entry| name_contains(&entry.name, lower_text))
    }

    fn toggle_mark_at(&mut self, row: usize) {
        let Some(name) = self.entry_at(row).map(|entry| entry.name.clone()) else {
            return;
        };
        if !self.marks.remove(&name) {
            self.marks.insert(name);
        }
        self.rebuild_mark_flags();
    }

    fn mark_rows(&mut self, rows: std::ops::RangeInclusive<usize>) {
        for row in rows {
            if let Some(entry) = self.entry_at(row) {
                self.marks.insert(entry.name.clone());
            }
        }
        self.rebuild_mark_flags();
    }

    fn refresh_view(&mut self) {
        let follow = self.cursor_entry().map(|entry| entry.name.clone());
        self.listing
            .rebuild(self.sort, self.show_hidden, self.filter.as_ref());
        self.after_listing_change(follow);
    }

    fn after_listing_change(&mut self, follow: Option<OsString>) {
        let cursor_was_visible = self.cursor_is_visible();
        self.prune_marks();
        self.rebuild_rows();
        self.cursor = follow
            .and_then(|name| self.row_of(&name))
            .unwrap_or_else(|| self.cursor.min(self.row_count().saturating_sub(1)));
        self.scroll_top = self.scroll_top.min(self.max_scroll_top());
        if cursor_was_visible {
            self.ensure_cursor_visible();
        }
    }

    fn cursor_is_visible(&self) -> bool {
        (self.scroll_top..self.scroll_top + self.viewport_rows).contains(&self.cursor)
    }

    fn prune_marks(&mut self) {
        if self.marks.is_empty() {
            return;
        }
        let visible: HashSet<&OsStr> = self
            .listing
            .visible_entries()
            .map(|entry| entry.name.as_os_str())
            .collect();
        self.marks.retain(|name| visible.contains(name.as_os_str()));
    }

    fn row_of(&self, name: &OsString) -> Option<usize> {
        let offset = usize::from(self.has_parent());
        // A typed name may be composed differently from the one on disk. The
        // exact name comes first because a file system may hold both forms,
        // and a reload must not move the cursor from one to the other.
        self.listing
            .visible_entries()
            .position(|entry| entry.name == *name)
            .or_else(|| {
                let name = name.to_str()?;
                self.listing.visible_entries().position(|entry| {
                    entry
                        .name
                        .to_str()
                        .is_some_and(|entry| same_name(entry, name))
                })
            })
            .map(|index| index + offset)
    }

    fn max_scroll_top(&self) -> usize {
        self.row_count().saturating_sub(self.viewport_rows)
    }

    fn rebuild_rows(&mut self) {
        let (format, digits, colors) = (self.size_format, self.size_digits, &self.extension_colors);
        let time_format = self.time_format;
        let parent = self
            .has_parent()
            .then(|| RowView::parent(self.listing.own(), format, digits, time_format, colors));
        self.rows = parent
            .into_iter()
            .chain(
                self.listing
                    .visible_entries()
                    .map(|entry| RowView::from_entry(entry, format, digits, time_format, colors)),
            )
            .collect();
        self.rebuild_mark_flags();
    }

    fn rebuild_mark_flags(&mut self) {
        let parent = self.has_parent().then_some(false);
        self.mark_flags = parent
            .into_iter()
            .chain(
                self.listing
                    .visible_entries()
                    .map(|entry| self.is_marked(&entry.name)),
            )
            .collect();
    }
}

fn name_starts_with(name: &OsStr, lower_prefix: &str) -> bool {
    nfc(&name.to_string_lossy())
        .to_lowercase()
        .starts_with(lower_prefix)
}

fn name_contains(name: &OsStr, lower_text: &str) -> bool {
    nfc(&name.to_string_lossy())
        .to_lowercase()
        .contains(lower_text)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::entry::TargetKind;
    use crate::location::ArchiveFormat;

    #[test]
    fn rows_have_no_parent_at_root() {
        let pane = pane_with("/", &["a", "b"]);

        assert_eq!(pane.row_count(), 2);
        assert_eq!(
            pane.entry_at(0).map(|e| &e.name),
            Some(&OsString::from("a"))
        );
    }

    #[test]
    fn set_directory_after_navigation_falls_back_to_first_row() {
        let mut pane = pane_with("/home", &["a", "b", "c"]);
        pane.cursor_bottom();
        pane.set_location(
            Location::new(PathBuf::from("/other")),
            Some(OsString::from("missing")),
        );

        pane.set_directory(entries(&["a", "b", "c"]));

        assert_eq!(pane.cursor(), 0);
    }

    #[test]
    fn set_directory_on_reload_follows_the_cursor_entry() {
        let mut pane = pane_with("/", &["a", "b", "c"]);
        pane.set_cursor(1);

        pane.set_directory(entries(&["b", "c", "d"]));

        assert_eq!(pane.cursor(), 0);
        assert_eq!(cursor_name(&pane), "b");
    }

    #[test]
    fn set_directory_follows_a_pending_name_composed_differently() {
        let mut pane = pane_with("/", &[]);

        pane.set_pending_cursor(Some(OsString::from("\u{304c}")));
        pane.set_directory(entries(&["a", "\u{304b}\u{3099}", "z"]));

        assert_eq!(cursor_name(&pane), "\u{304b}\u{3099}");
    }

    #[test]
    fn set_directory_prefers_the_exact_name_to_one_composed_differently() {
        let mut pane = pane_with("/", &[]);

        pane.set_pending_cursor(Some(OsString::from("\u{304c}")));
        pane.set_directory(entries(&["\u{304b}\u{3099}", "\u{304c}"]));

        assert_eq!(cursor_name(&pane), "\u{304c}");
    }

    #[test]
    fn set_directory_on_reload_keeps_the_row_when_the_entry_is_gone() {
        let mut pane = pane_with("/", &["a", "b", "c", "d"]);
        pane.set_cursor(1);

        pane.set_directory(entries(&["a", "c", "d"]));
        assert_eq!(pane.cursor(), 1);
        assert_eq!(cursor_name(&pane), "c");

        pane.set_cursor(2);
        pane.set_directory(entries(&["a"]));
        assert_eq!(pane.cursor(), 0);
    }

    #[test]
    fn set_directory_on_reload_keeps_the_scroll_and_marks_of_remaining_entries() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(2);
        pane.set_cursor(3);
        pane.mark_down();
        pane.mark_down();
        assert_eq!(pane.scroll_top(), 3);

        pane.set_directory(entries(&["a", "b", "c", "e", "f"]));

        assert_eq!(pane.scroll_top(), 3);
        assert_eq!(marked(&pane), ["e"]);
    }

    #[test]
    fn a_reload_keeps_a_wheel_scroll() {
        let names: Vec<String> = (0..20).map(|i| format!("f{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut pane = pane_with("/", &names);
        pane.set_viewport_rows(5);
        pane.scroll_by(10);

        pane.set_directory(entries(&names));

        assert_eq!((pane.cursor(), pane.scroll_top()), (0, 10));
    }

    #[test]
    fn a_reload_scrolls_to_a_visible_cursor_entry_that_moved_out_of_view() {
        let mut pane = pane_with("/", &["x", "y"]);
        pane.set_viewport_rows(2);

        pane.set_directory(entries(&["a", "b", "c", "x", "y"]));

        assert_eq!((pane.cursor(), pane.scroll_top()), (3, 2));
    }

    #[test]
    fn set_directory_on_reload_drops_marks_on_vanished_entries_so_targets_fall_back_to_the_cursor()
    {
        let mut pane = pane_with("/", &["a", "b", "c"]);
        pane.set_cursor(1);
        pane.mark_down();

        pane.set_directory(entries(&["a", "c"]));

        let targets = pane.targets().unwrap();
        assert_eq!(names(targets.entries.iter().collect()), ["c"]);
    }

    #[test]
    fn marked_summary_leaves_out_the_sizes_of_directories_and_links_to_them() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(vec![
            sized(file("a"), 10),
            sized(file("b"), 5),
            sized(dir("d"), 4096),
            sized(
                Entry {
                    kind: EntryKind::Symlink {
                        target: Some(TargetKind::Dir),
                    },
                    ..file("l")
                },
                100,
            ),
        ]));
        pane.invert_marks(true);

        assert_eq!(pane.marked_summary(), (4, 15));
    }

    #[test]
    fn the_parent_row_takes_the_listing_own_entry_when_there_is_one() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/home/user")));
        pane.set_directory(Directory {
            own: Some(Entry {
                size: 7,
                ..dir("user")
            }),
            entries: vec![file("a")],
        });

        let (_, entry) = pane.cursor_target().unwrap();

        assert_eq!(entry.size, 7);
    }

    #[test]
    fn the_parent_row_stands_for_the_location_in_its_parent_without_an_own_entry() {
        let zip = Location::archive_root(PathBuf::from("/a/b/c.zip"), Some(ArchiveFormat::Zip));

        assert_eq!(
            Pane::new(Location::new(PathBuf::from("/home/user"))).cursor_target(),
            Some((Location::new(PathBuf::from("/home")), dir("user")))
        );
        assert_eq!(
            Pane::new(zip.clone()).cursor_target(),
            Some((Location::new(PathBuf::from("/a/b")), file("c.zip")))
        );
        assert_eq!(
            Pane::new(zip.child("d")).cursor_target(),
            Some((zip, dir("d")))
        );
    }

    #[test]
    fn targets_are_the_marked_entries_wherever_the_cursor_is() {
        let mut pane = pane_with("/home", &["a", "b", "c"]);
        pane.set_cursor(1);
        pane.mark_down();
        pane.mark_down();

        let targets = pane.targets().unwrap();
        assert_eq!(names(targets.entries.iter().collect()), ["a", "b"]);

        pane.set_cursor(0);
        let targets = pane.targets().unwrap();
        assert_eq!(targets.location, Location::new(PathBuf::from("/home")));
        assert_eq!(names(targets.entries.iter().collect()), ["a", "b"]);
    }

    #[test]
    fn rows_are_shared_until_the_listing_changes() {
        let mut pane = pane_with("/home", &["a", "b"]);
        let before = pane.rows();

        pane.cursor_down();
        assert!(Arc::ptr_eq(&before, &pane.rows()));
        assert_eq!(before.len(), 3);
        assert_eq!(before[0].name, "..");

        pane.set_directory(entries(&["c"]));
        assert!(!Arc::ptr_eq(&before, &pane.rows()));
        assert_eq!(pane.rows().len(), 2);
    }

    #[test]
    fn mark_flags_are_shared_until_the_marks_change() {
        let mut pane = pane_with("/home", &["a", "b"]);
        let before = pane.mark_flags();

        pane.cursor_down();
        assert!(Arc::ptr_eq(&before, &pane.mark_flags()));

        pane.mark_down();
        let after = pane.mark_flags();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.as_ref(), [false, true, false]);
    }

    #[test]
    fn set_location_drops_the_marks_and_keeps_the_filter() {
        let mut pane = pane_with("/", &["a", "b"]);
        pane.set_filter(Filter::parse("a*").unwrap());
        pane.mark_down();

        pane.set_location(Location::new(PathBuf::from("/other")), None);
        pane.set_directory(entries(&["a", "b"]));

        assert_eq!(marked(&pane), Vec::<String>::new());
        assert_eq!(pane.row_count(), 2);
    }

    #[test]
    fn set_sort_keeps_the_cursor_on_its_entry_and_keeps_the_marks() {
        let mut pane = pane_with("/home", &["a", "b", "c"]);
        pane.set_cursor(2);
        pane.mark_down();
        pane.set_cursor(1);

        pane.set_sort(SortSpec {
            descending: true,
            ..SortSpec::default()
        });

        assert_eq!(pane.cursor(), 3);
        assert_eq!(cursor_name(&pane), "a");
        assert_eq!(marked(&pane), ["b"]);
    }

    #[test]
    fn toggle_hidden_shows_hidden_entries_and_clears_the_marks() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(vec![
            Entry {
                hidden: true,
                ..file(".h")
            },
            file("a"),
        ]));
        pane.mark_down();

        pane.toggle_hidden();

        assert_eq!(pane.row_count(), 2);
        assert_eq!(marked(&pane), Vec::<String>::new());
    }

    #[test]
    fn set_filter_applies_a_new_filter_and_clears_the_marks() {
        let mut pane = pane_with("/", &["a.png", "b.png", "c.txt"]);
        pane.mark_down();

        assert!(pane.set_filter(Filter::parse("*.png").unwrap()));

        assert_eq!(pane.row_count(), 2);
        assert_eq!(marked(&pane), Vec::<String>::new());
    }

    #[test]
    fn set_filter_does_nothing_when_the_filter_is_unchanged() {
        let mut pane = pane_with("/", &["a.png", "b.png", "c.txt"]);
        pane.set_filter(Filter::parse("*.png").unwrap());
        pane.mark_down();

        assert!(!pane.set_filter(Filter::parse("*.png").unwrap()));

        assert_eq!(marked(&pane), ["a.png"]);
    }

    #[test]
    fn a_zero_row_viewport_still_shows_the_cursor_row() {
        let mut pane = pane_with("/", &["a", "b", "c"]);
        pane.cursor_down();

        pane.set_viewport_rows(0);

        assert_eq!(pane.scroll_top(), pane.cursor());
    }

    #[test]
    fn a_viewport_change_keeps_a_wheel_scroll() {
        let names: Vec<String> = (0..20).map(|i| format!("f{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut pane = pane_with("/", &names);
        pane.set_viewport_rows(5);
        pane.scroll_by(10);

        pane.set_viewport_rows(6);

        assert_eq!((pane.cursor(), pane.scroll_top()), (0, 10));
    }

    #[test]
    fn growing_the_viewport_pulls_the_view_back_to_the_last_page() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(2);
        pane.cursor_bottom();
        assert_eq!(pane.scroll_top(), 3);

        pane.set_viewport_rows(5);

        assert_eq!(
            pane.scroll_top(),
            0,
            "all five rows fit, yet the top stays at 3"
        );
    }

    #[test]
    fn set_cursor_ignores_a_row_past_the_end() {
        let mut pane = pane_with("/", &["a", "b"]);
        pane.set_cursor(1);

        pane.set_cursor(5);

        assert_eq!(pane.cursor(), 1);
    }

    #[test]
    fn restore_position_clamps_to_the_rows() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(2);

        pane.restore_position(10, 10);

        assert_eq!((pane.cursor(), pane.scroll_top()), (4, 3));
    }

    #[test]
    fn cursor_down_and_up_wrap_around() {
        let mut pane = pane_with("/home", &["a", "b"]);
        pane.cursor_bottom();

        pane.cursor_down();
        assert_eq!(pane.cursor(), 0);
        pane.cursor_up();
        assert_eq!(pane.cursor(), 2);
    }

    #[test]
    fn cursor_moves_do_nothing_on_empty_listing() {
        let mut pane = pane_with("/", &[]);

        pane.cursor_up();
        pane.cursor_down();
        pane.cursor_page_up();
        pane.cursor_page_down();
        pane.cursor_top();
        pane.cursor_bottom();
        pane.mark_down();
        pane.mark_up();
        pane.cursor_next_mark();
        pane.cursor_prev_mark();
        pane.jump_to('a');

        assert_eq!(pane.cursor(), 0);
        assert_eq!(pane.scroll_top(), 0);
    }

    #[test]
    fn cursor_page_down_stops_at_last_row() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(3);

        pane.cursor_page_down();
        assert_eq!(pane.cursor(), 3);
        pane.cursor_page_down();
        assert_eq!(pane.cursor(), 4);
        pane.cursor_page_down();
        assert_eq!(pane.cursor(), 4);
    }

    #[test]
    fn cursor_page_up_stops_at_first_row() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(3);
        pane.cursor_bottom();

        pane.cursor_page_up();
        assert_eq!(pane.cursor(), 1);
        pane.cursor_page_up();
        assert_eq!(pane.cursor(), 0);
        pane.cursor_page_up();
        assert_eq!(pane.cursor(), 0);
    }

    #[test]
    fn cursor_page_down_and_up_move_the_view_by_a_page_and_keep_the_cursor_position() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
        pane.set_viewport_rows(4);
        pane.cursor_down();

        pane.cursor_page_down();
        assert_eq!((pane.scroll_top(), pane.cursor()), (4, 5));
        pane.cursor_page_down();
        assert_eq!((pane.scroll_top(), pane.cursor()), (6, 9));
        pane.cursor_page_up();
        assert_eq!((pane.scroll_top(), pane.cursor()), (2, 5));
        pane.cursor_page_up();
        assert_eq!((pane.scroll_top(), pane.cursor()), (0, 1));
    }

    #[test]
    fn scroll_follows_cursor_down_and_up() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(2);

        pane.cursor_down();
        assert_eq!(pane.scroll_top(), 0);
        pane.cursor_down();
        assert_eq!(pane.scroll_top(), 1);
        pane.cursor_bottom();
        assert_eq!(pane.scroll_top(), 3);
        pane.cursor_top();
        assert_eq!(pane.scroll_top(), 0);
    }

    #[test]
    fn shrinking_viewport_keeps_cursor_visible() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(5);
        pane.cursor_bottom();

        pane.set_viewport_rows(2);

        assert_eq!(pane.scroll_top(), 3);
    }

    #[test]
    fn scroll_by_moves_the_view_within_bounds_without_moving_the_cursor() {
        let mut pane = pane_with("/", &["a", "b", "c", "d", "e"]);
        pane.set_viewport_rows(2);

        pane.scroll_by(2);
        assert_eq!((pane.scroll_top(), pane.cursor()), (2, 0));
        pane.scroll_by(10);
        assert_eq!(pane.scroll_top(), 3);
        pane.scroll_by(-10);
        assert_eq!(pane.scroll_top(), 0);
    }

    #[test]
    fn mark_down_toggles_and_stops_at_the_end() {
        let mut pane = pane_with("/", &["a", "b"]);

        pane.mark_down();
        assert_eq!(marked(&pane), ["a"]);
        assert_eq!(pane.cursor(), 1);
        pane.mark_down();
        assert_eq!(marked(&pane), ["a", "b"]);
        assert_eq!(pane.cursor(), 1);
        pane.mark_down();
        assert_eq!(marked(&pane), ["a"]);
        assert_eq!(pane.cursor(), 1);
    }

    #[test]
    fn mark_up_toggles_and_stops_at_the_top() {
        let mut pane = pane_with("/", &["a", "b"]);
        pane.set_cursor(1);

        pane.mark_up();
        assert_eq!(marked(&pane), ["b"]);
        assert_eq!(pane.cursor(), 0);
        pane.mark_up();
        assert_eq!(marked(&pane), ["a", "b"]);
        assert_eq!(pane.cursor(), 0);
    }

    #[test]
    fn parent_row_cannot_be_marked() {
        let mut pane = pane_with("/home", &["a"]);

        pane.mark_down();

        assert_eq!(marked(&pane), Vec::<String>::new());
        assert_eq!(pane.cursor(), 1);
    }

    #[test]
    fn mark_range_above_marks_from_the_nearest_mark_above() {
        let mut pane = pane_with("/home", &["a", "b", "c", "d"]);
        pane.set_cursor(1);
        pane.mark_down();
        pane.set_cursor(3);
        pane.mark_down();

        pane.mark_range_above();

        assert_eq!(marked(&pane), ["a", "c", "d"]);
    }

    #[test]
    fn mark_range_above_does_nothing_without_a_mark_above() {
        let mut pane = pane_with("/home", &["a", "b", "c"]);
        pane.set_cursor(3);
        pane.mark_up();
        pane.set_cursor(1);

        pane.mark_range_above();

        assert_eq!(marked(&pane), ["c"]);
    }

    #[test]
    fn mark_range_below_marks_down_to_the_nearest_mark_below() {
        let mut pane = pane_with("/home", &["a", "b", "c", "d", "e"]);
        pane.set_cursor(4);
        pane.mark_up();
        pane.set_cursor(2);
        pane.mark_up();
        pane.set_cursor(0);

        pane.mark_range_below();
        assert_eq!(marked(&pane), ["a", "b", "d"]);

        pane.set_cursor(2);
        pane.mark_range_below();
        assert_eq!(marked(&pane), ["a", "b", "c", "d"]);

        pane.clear_marks();
        pane.set_cursor(2);
        pane.mark_range_below();
        assert_eq!(marked(&pane), Vec::<String>::new());
    }

    #[test]
    fn invert_marks_flips_the_files_and_the_directories_only_when_asked() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(vec![dir("d"), file("a"), file("b")]));

        pane.invert_marks(false);
        assert_eq!(marked(&pane), ["a", "b"]);
        pane.invert_marks(true);
        assert_eq!(marked(&pane), ["d"]);
    }

    #[test]
    fn mark_matching_adds_files_only() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(vec![dir("d.png"), file("a.png"), file("b.txt")]));
        pane.set_cursor(2);
        pane.mark_down();

        pane.mark_matching(&Filter::parse("*.png").unwrap().unwrap());

        assert_eq!(marked(&pane), ["a.png", "b.txt"]);
    }

    #[test]
    fn cursor_next_mark_and_cursor_prev_mark_wrap_around() {
        let mut pane = pane_with("/home", &["a", "b", "c"]);
        pane.set_cursor(1);
        pane.mark_down();
        pane.set_cursor(3);
        pane.mark_down();
        pane.set_cursor(0);

        pane.cursor_next_mark();
        assert_eq!(pane.cursor(), 1);
        pane.cursor_next_mark();
        assert_eq!(pane.cursor(), 3);
        pane.cursor_next_mark();
        assert_eq!(pane.cursor(), 1);
        pane.cursor_prev_mark();
        assert_eq!(pane.cursor(), 3);
        pane.cursor_prev_mark();
        assert_eq!(pane.cursor(), 1);
    }

    #[test]
    fn jump_to_moves_to_the_next_name_with_the_letter_in_any_case_and_wraps() {
        let mut pane = pane_with("/home", &["alpha", "beta", "Bravo"]);

        pane.jump_to('b');
        assert_eq!(pane.cursor(), 2);
        pane.jump_to('B');
        assert_eq!(pane.cursor(), 3);
        pane.jump_to('b');
        assert_eq!(pane.cursor(), 2);
    }

    #[test]
    fn search_moves_between_matches() {
        let mut pane = pane_with("/home", &["ab", "ac", "b", "AD"]);

        assert!(pane.search_first("A", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "ab");
        assert!(pane.search_next("a", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "ac");
        assert!(pane.search_next("a", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "AD");
        assert!(pane.search_next("a", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "ab");
        assert!(pane.search_prev("a", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "AD");
        assert!(!pane.search_first("x", SearchMatch::Start));
        assert_eq!(cursor_name(&pane), "AD");
    }

    #[test]
    fn search_anywhere_matches_inside_names_in_any_case() {
        let mut pane = pane_with("/home", &["ab", "c", "XBY", "zb"]);

        assert!(pane.search_first("B", SearchMatch::Anywhere));
        assert_eq!(cursor_name(&pane), "ab");
        assert!(pane.search_next("b", SearchMatch::Anywhere));
        assert_eq!(cursor_name(&pane), "XBY");
        assert!(pane.search_next("b", SearchMatch::Anywhere));
        assert_eq!(cursor_name(&pane), "zb");
        assert!(pane.search_prev("b", SearchMatch::Anywhere));
        assert_eq!(cursor_name(&pane), "XBY");
        assert!(!pane.search_first("ba", SearchMatch::Anywhere));
        assert_eq!(cursor_name(&pane), "XBY");
    }

    #[test]
    fn search_and_jump_match_decomposed_names() {
        let decomposed = "\u{30a2}\u{30d5}\u{309a}\u{30ea}";
        let mut pane = pane_with("/home", &["a", decomposed]);

        assert!(pane.search_first("\u{30a2}\u{30d7}", SearchMatch::Anywhere));
        assert_eq!(pane.cursor(), 2);
        pane.set_cursor(0);
        pane.jump_to('\u{30a2}');
        assert_eq!(pane.cursor(), 2);
    }

    #[test]
    fn set_size_format_rewrites_the_rows() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        pane.set_directory(directory(vec![sized(file("a"), 1_234_567)]));

        pane.set_size_format(SizeFormat::Comma);

        assert_eq!(pane.rows()[0].size, "1,234,567");
    }

    #[test]
    fn enter_records_a_visit_and_moves_within_the_history_on_a_position() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        enter(
            &mut pane,
            Location::new(PathBuf::from("/a")),
            HistoryMove::Visit,
        );
        enter(
            &mut pane,
            Location::new(PathBuf::from("/b")),
            HistoryMove::Visit,
        );

        enter(
            &mut pane,
            Location::new(PathBuf::from("/a")),
            HistoryMove::Position { pos: 0, step: None },
        );

        assert_eq!(
            pane.history().items(),
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
        assert_eq!(pane.history().pos(), 0);
    }

    #[test]
    fn enter_does_not_record_a_place_inside_an_archive() {
        let mut pane = Pane::new(Location::new(PathBuf::from("/")));
        enter(
            &mut pane,
            Location::new(PathBuf::from("/a")),
            HistoryMove::Visit,
        );

        enter(
            &mut pane,
            Location::archive_root(PathBuf::from("/a/x.zip"), Some(ArchiveFormat::Zip)),
            HistoryMove::Visit,
        );

        assert_eq!(pane.history().items(), [PathBuf::from("/a")]);
    }

    #[cfg(windows)]
    #[test]
    fn enter_remembers_the_place_on_each_drive_outside_archives() {
        let mut pane = Pane::new(Location::new(PathBuf::from(r"C:\")));
        enter(
            &mut pane,
            Location::new(PathBuf::from(r"C:\Users")),
            HistoryMove::Visit,
        );

        enter(
            &mut pane,
            Location::archive_root(PathBuf::from(r"D:\x.zip"), Some(ArchiveFormat::Zip)),
            HistoryMove::Visit,
        );

        assert_eq!(
            pane.drive_memory(),
            &HashMap::from([('C', PathBuf::from(r"C:\Users"))])
        );
    }

    fn pane_with(base: &str, names: &[&str]) -> Pane {
        let mut pane = Pane::new(Location::new(PathBuf::from(base)));
        pane.set_directory(entries(names));
        pane
    }

    fn entries(names: &[&str]) -> Directory {
        directory(names.iter().map(|name| file(name)).collect())
    }

    fn directory(entries: Vec<Entry>) -> Directory {
        Directory { own: None, entries }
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

    fn sized(entry: Entry, size: u64) -> Entry {
        Entry { size, ..entry }
    }

    fn enter(pane: &mut Pane, target: Location, history: HistoryMove) {
        pane.enter(target, None, entries(&[]), history, Passwords::default());
    }

    fn names(entries: Vec<&Entry>) -> Vec<String> {
        entries
            .into_iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect()
    }

    fn marked(pane: &Pane) -> Vec<String> {
        names(pane.marked_entries().collect())
    }

    fn cursor_name(pane: &Pane) -> String {
        pane.cursor_entry().map_or_else(
            || "..".to_owned(),
            |e| e.name.to_string_lossy().into_owned(),
        )
    }
}
