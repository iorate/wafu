use std::mem::{Discriminant, discriminant};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{App, Effect, MouseInput, POPUP_ROWS_DEFAULT, Side};
use crate::command::Command;
use crate::compare::{CompareSpec, names_to_mark};
use crate::error::AppError;
use crate::filter::Filter;
use crate::key::{Key, KeyBase, NamedKey};
use crate::location::Location;
use crate::operation::{OperationKind, Reply};
use crate::pane::HistoryMove;
use crate::path::resolve_input;
use crate::popup::{
    ChoiceKind, ComparePopup, ConflictChoice, ConflictPopup, InputKind, InputPopup, ListItem,
    ListPopup, ListTarget, MenuInput, PalettePopup, PasswordPurpose, Popup, Response, SearchPopup,
    SortPopup, menu_input,
};
use crate::text::{hide_unprintable, name_problem, same_name};
use crate::view::{InputField, ItemKind, PopupItem, PopupLine, PopupLines, PopupView};

impl App {
    pub(super) fn open_sort(&mut self) {
        let sort = self.active_pane().sort();
        self.popup = Some(Popup::Sort(SortPopup::new(sort)));
    }

    pub(super) fn open_compare(&mut self) {
        if self
            .pane(self.active.other())
            .location()
            .base
            .as_os_str()
            .is_empty()
        {
            self.log.push(
                AppError::NoOtherLocation {
                    command: Command::MarkCompare,
                }
                .to_string(),
            );
            return;
        }
        self.popup = Some(Popup::Compare(ComparePopup::new(self.compare)));
    }

    pub(super) fn open_input(&mut self, kind: InputKind) {
        let pane = self.active_pane();
        let text = match &kind {
            InputKind::Filter => pane
                .filter()
                .map(|filter| filter.pattern().to_owned())
                .unwrap_or_default(),
            InputKind::GoToPath { dir } => dir.to_string_lossy().into_owned(),
            InputKind::MarkGlob
            | InputKind::Find { .. }
            | InputKind::Rename { .. }
            | InputKind::NewDir { .. }
            | InputKind::NewFile { .. }
            | InputKind::NewText { .. }
            | InputKind::Run { .. }
            | InputKind::RunCommandLine
            | InputKind::ConflictRename { .. }
            | InputKind::ArchivePassword { .. }
            | InputKind::Compress { .. } => String::new(),
        };
        self.popup = Some(Popup::Input(InputPopup::single(kind, text, None)));
    }

    pub(super) fn open_find(&mut self) {
        let location = self.active_pane().location();
        if location.in_archive() {
            let command = Command::Find;
            self.log.push(AppError::InArchive { command }.to_string());
            return;
        }
        let dir = location.base.clone();
        self.open_input(InputKind::Find { dir });
    }

    pub(super) fn open_search(&mut self) {
        let pane = self.active_pane();
        self.popup = Some(Popup::Search(SearchPopup {
            query: String::new(),
            origin_cursor: pane.cursor(),
            origin_scroll_top: pane.scroll_top(),
        }));
    }

    pub(super) fn open_palette(&mut self) {
        let externals = self.config.commands.keys().cloned().collect();
        self.popup = Some(Popup::Palette(PalettePopup::new(
            self.context(),
            self.os,
            externals,
        )));
    }

    pub(super) fn open_history(&mut self) {
        self.popup = Some(Popup::List(self.history_list(self.active, String::new())));
    }

    pub(super) fn open_bookmarks(&mut self) {
        let popup = ListPopup::bookmarks(&self.config.bookmarks, &self.home);
        self.popup = Some(Popup::List(popup));
    }

    pub(super) fn open_drives(&mut self, letters: &[char]) {
        let popup = ListPopup::drives(letters, self.drive_of_active());
        self.popup = Some(Popup::List(popup));
    }

    // The popup is taken out first and put back unless the key closed it.
    pub(super) fn popup_key(&mut self, key: Key, effects: &mut Vec<Effect>) {
        // As in the file list, a key with a modifier is another key. Alt
        // alone scrolls a list without a cursor.
        if key.modified() {
            if key.alt
                && !key.ctrl
                && !key.shift
                && let Some((lines, count)) = self.popup.as_mut().and_then(Popup::line_scroll)
            {
                lines.scroll_key(key.base, count, self.popup_line_rows);
            }
            return;
        }
        match self.popup.take() {
            Some(Popup::Input(popup)) => self.input_popup_key(popup, key, effects),
            Some(Popup::Rename(popup)) => match key.base {
                KeyBase::Named(NamedKey::Escape) => {}
                KeyBase::Named(NamedKey::Enter) => self.confirm_batch_rename(popup, effects),
                _ => self.popup = Some(Popup::Rename(popup)),
            },
            Some(Popup::Search(popup)) => self.search_popup_key(popup, key),
            Some(Popup::List(popup)) if key.base == KeyBase::Named(NamedKey::Tab) => {
                match popup.history_side() {
                    Some(side) => {
                        // The other history is another list, but the same kind
                        // of popup, so the follow-up would keep the old top,
                        // and does nothing at all when the two histories have
                        // as many rows and the cursor on the same one.
                        self.popup_top = 0;
                        let other = self.history_list(side.other(), popup.query);
                        self.popup = Some(Popup::List(other));
                        self.show_popup_cursor();
                    }
                    None => self.popup = Some(Popup::List(popup)),
                }
            }
            Some(popup) => {
                // As in the file list, so that the cursor keeps its place on
                // the screen.
                let page = match key.base {
                    KeyBase::Named(NamedKey::PageUp) => {
                        self.popup_top = self.popup_top.saturating_sub(self.popup_rows);
                        true
                    }
                    KeyBase::Named(NamedKey::PageDown) => {
                        self.popup_top = self.popup_top.saturating_add(self.popup_rows);
                        true
                    }
                    _ => false,
                };
                self.menu(popup, MenuInput::Key(key), effects);
                // The follow-up leaves the view alone while the cursor stays
                // where it is, as it does at either end of the list.
                if page {
                    self.show_popup_cursor();
                }
            }
            None => {}
        }
    }

    pub(super) fn popup_mouse(&mut self, input: MouseInput, effects: &mut Vec<Effect>) {
        let input = match input {
            MouseInput::PopupClick { row } => MenuInput::Click { row },
            MouseInput::PopupDoubleClick { row } => MenuInput::DoubleClick { row },
            MouseInput::PopupWheel { rows } => {
                self.scroll_popup(rows);
                return;
            }
            MouseInput::PopupScrollTo { top } => {
                if let Some((lines, count)) = self.popup.as_mut().and_then(Popup::line_scroll) {
                    lines.scroll_to(top, count, self.popup_line_rows);
                }
                return;
            }
            _ => return,
        };
        if let Some(popup) = self.popup.take() {
            self.menu(popup, input, effects);
        }
    }

    pub(super) fn set_popup_rows(&mut self, rows: usize) {
        // A list that is going away reports no rows, which says nothing about
        // the list of the next popup.
        if rows == 0 {
            return;
        }
        self.popup_rows = rows;
        // The popup was placed with the rows of the list before it, and
        // keeping the cursor in view would leave it wherever that put it.
        if !self.popup_rows_reported {
            self.popup_rows_reported = true;
            self.popup_top = 0;
        }
        self.show_popup_cursor();
    }

    pub(super) fn set_popup_line_rows(&mut self, area: Option<usize>, lines: &[(usize, usize)]) {
        let Some((scroll, count)) = self.popup.as_mut().and_then(Popup::line_scroll) else {
            return;
        };
        if let Some(area) = area {
            self.popup_line_rows = area.max(1);
        }
        // Only after both are in: a pull-back against a new area and the rows
        // of the old width goes too far, and nothing moves the top forward again.
        scroll.set_rows(lines, count, self.popup_line_rows);
    }

    // The pane's listing was read again, so a name in the way may have come
    // or gone.
    pub(super) fn replan_rename(&mut self) {
        if let Some(Popup::Rename(popup)) = &mut self.popup {
            popup.replan(self.panes[self.active.index()].listing().entries(), self.os);
        }
    }

    pub(super) fn popup_shape(&self) -> Option<(Discriminant<Popup>, usize, usize)> {
        self.popup
            .as_ref()
            .map(|popup| (discriminant(popup), popup.list_cursor(), popup.list_rows()))
    }

    pub(super) fn follow_popup(&mut self, before: Option<(Discriminant<Popup>, usize, usize)>) {
        let after = self.popup_shape();
        if after == before {
            return;
        }
        // Another kind of popup is another list to the UI, which reads the
        // generation to start it afresh.
        if before.map(|(kind, _, _)| kind) != after.map(|(kind, _, _)| kind) {
            self.popup_top = 0;
            self.popup_rows_reported = false;
            // The most the UI gives a list of lines. An area left smaller by
            // the popup before would show a list that fits as one that
            // scrolls until the UI reports, and the popup would change height.
            self.popup_line_rows = POPUP_ROWS_DEFAULT;
            self.popup_generation = self.popup_generation.wrapping_add(1);
        }
        self.show_popup_cursor();
    }

    pub(super) fn input_changed(&mut self, field: usize, text: String) {
        match &mut self.popup {
            Some(Popup::Input(popup)) => popup.set_text(field, text),
            Some(Popup::Rename(popup)) => {
                popup.set_text(field, text);
                popup.replan(self.panes[self.active.index()].listing().entries(), self.os);
            }
            Some(Popup::Palette(popup)) if field == 0 => {
                popup.set_query(text);
                // Neither the cursor nor the row count need change with the
                // query, so the follow-up would not bring the top back.
                self.popup_top = 0;
            }
            Some(Popup::List(popup)) if field == 0 && popup.filters() => {
                popup.set_query(text);
                self.popup_top = 0;
            }
            Some(Popup::Search(popup)) if field == 0 => {
                let matching = self.config.filelist.search_match;
                let pane = &mut self.panes[self.active.index()];
                if text.is_empty() {
                    pane.restore_position(popup.origin_cursor, popup.origin_scroll_top);
                    popup.query = text;
                } else if pane.search_first(&text, matching) {
                    popup.query = text;
                }
                // Otherwise the text is refused and the view keeps the old query.
                // The whole text is tried, not the last character, since it may
                // have been pasted.
            }
            Some(
                Popup::Sort(_)
                | Popup::Compare(_)
                | Popup::List(_)
                | Popup::Choice(_)
                | Popup::Conflict(_)
                | Popup::Palette(_)
                | Popup::Search(_),
            )
            | None => {}
        }
    }

    pub(super) fn popup_view(&self) -> Option<PopupView> {
        let view = match self.popup.as_ref() {
            Some(popup) => self.open_popup_view(popup),
            None => self.operation_view().or_else(|| self.loading_view())?,
        };
        let lines = |lines: Vec<PopupLine>| {
            lines
                .into_iter()
                .map(|line| PopupLine {
                    text: hide_unprintable(line.text),
                    ..line
                })
                .collect()
        };
        Some(PopupView {
            message: view.message.map(hide_unprintable),
            note: view.note.map(hide_unprintable),
            lines: view.lines.map(|view| PopupLines {
                shown: lines(view.shown),
                before: lines(view.before),
                tail: lines(view.tail),
                ..view
            }),
            items: view.items.map(|items| {
                items
                    .into_iter()
                    .map(|item| PopupItem {
                        label: hide_unprintable(item.label),
                        ..item
                    })
                    .collect()
            }),
            ..view
        })
    }

    pub(super) fn popup_status(&self, view: Option<&PopupView>) -> Option<String> {
        let label = view
            .and_then(|view| Some(view.items.as_ref()?.get(view.cursor?)?.label.clone()))
            .unwrap_or_default();
        let source = match self.popup.as_ref()? {
            Popup::Input(_) | Popup::Search(_) | Popup::Rename(_) => return None,
            Popup::Palette(popup) => {
                let command = popup.selected();
                if let Some(description) = command.as_ref().and_then(Command::description) {
                    return Some(format!("{label}: {description}"));
                }
                match command {
                    Some(Command::External(name)) => self
                        .config
                        .commands
                        .get(&name)
                        .map(|line| line.source().to_owned()),
                    _ => None,
                }
            }
            Popup::List(popup) => popup.selected().and_then(|item| item.source.clone()),
            Popup::Sort(_) | Popup::Compare(_) | Popup::Choice(_) | Popup::Conflict(_) => None,
        };
        Some(match source {
            Some(source) => format!("{label} -> {}", hide_unprintable(source)),
            None => label,
        })
    }

    fn open_popup_view(&self, popup: &Popup) -> PopupView {
        let view = match popup {
            Popup::Sort(popup) => PopupView {
                title: "Sort".to_owned(),
                items: Some(popup.items()),
                cursor: Some(popup.cursor),
                ..PopupView::default()
            },
            Popup::Compare(popup) => PopupView {
                title: "Mark (compare)".to_owned(),
                items: Some(popup.items()),
                cursor: Some(popup.cursor),
                ..PopupView::default()
            },
            Popup::Input(popup) => PopupView {
                title: popup.kind.title().to_owned(),
                message: popup.message(),
                fields: popup.fields.clone(),
                note: popup.note(),
                ..PopupView::default()
            },
            Popup::Search(popup) => PopupView {
                title: "Search".to_owned(),
                fields: vec![InputField::new(popup.query.clone())],
                ..PopupView::default()
            },
            Popup::Palette(popup) => PopupView {
                title: "Palette".to_owned(),
                fields: vec![InputField::new(popup.query.clone())],
                items: Some(
                    popup
                        .matches
                        .iter()
                        .map(|command| PopupItem {
                            label: command.to_string(),
                            detail: self
                                .config
                                .keys
                                .keys_for(popup.context, command)
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", "),
                            kind: ItemKind::Choice,
                        })
                        .collect(),
                ),
                cursor: popup.selected().map(|_| popup.cursor),
                ..PopupView::default()
            },
            Popup::List(popup) => PopupView {
                title: popup.title().to_owned(),
                note: popup
                    .items
                    .is_empty()
                    .then(|| popup.empty_message().to_owned()),
                fields: if popup.filters() && !popup.items.is_empty() {
                    vec![InputField::new(popup.query.clone())]
                } else {
                    Vec::new()
                },
                items: (!popup.items.is_empty()).then(|| popup.items()),
                cursor: popup.selected().map(|_| popup.cursor),
                ..PopupView::default()
            },
            Popup::Choice(popup) => PopupView {
                title: popup.title().to_owned(),
                message: popup.message.clone(),
                lines: popup.lines(self.popup_line_rows),
                items: Some(popup.items()),
                cursor: Some(popup.cursor),
                ..PopupView::default()
            },
            Popup::Conflict(popup) => PopupView {
                title: "File exists".to_owned(),
                message: Some(popup.dest.display().to_string()),
                items: Some(popup.items()),
                cursor: Some(popup.cursor),
                ..PopupView::default()
            },
            Popup::Rename(popup) => PopupView {
                title: popup.title().to_owned(),
                fields: popup.fields.clone(),
                note: Some(popup.note()),
                lines: Some(popup.lines(self.popup_line_rows)),
                ..PopupView::default()
            },
        };
        PopupView {
            scroll_top: self.popup_top,
            generation: self.popup_generation,
            ..view
        }
    }

    fn show_popup_cursor(&mut self) {
        let Some(popup) = &self.popup else {
            self.popup_top = 0;
            return;
        };
        let cursor = popup.list_cursor();
        if cursor < self.popup_top {
            self.popup_top = cursor;
        } else if cursor >= self.popup_top + self.popup_rows {
            self.popup_top = cursor + 1 - self.popup_rows;
        }
        self.popup_top = self
            .popup_top
            .min(popup.list_rows().saturating_sub(self.popup_rows));
    }

    fn scroll_popup(&mut self, rows: i32) {
        let Some(popup) = &mut self.popup else {
            return;
        };
        if let Some((lines, count)) = popup.line_scroll() {
            lines.scroll_by(i64::from(rows), count, self.popup_line_rows);
            return;
        }
        let top = i64::try_from(self.popup_top).unwrap_or(i64::MAX) + i64::from(rows);
        self.popup_top = usize::try_from(top)
            .unwrap_or(0)
            .min(popup.list_rows().saturating_sub(self.popup_rows));
    }

    fn loading_view(&self) -> Option<PopupView> {
        let (preview, request) = self.preview_loading().unzip();
        let targets: Vec<String> = self
            .navigation_target()
            .into_iter()
            .chain(preview)
            .collect();
        let parts: Vec<String> = self
            .listing_drives()
            .then(|| "Listing drives".to_owned())
            .into_iter()
            .chain((!targets.is_empty()).then(|| format!("Reading {}", targets.join(", "))))
            .collect();
        (!parts.is_empty()).then(|| PopupView {
            title: "Loading".to_owned(),
            message: Some(parts.join(", ")),
            progress: true,
            // Each request for a preview waits out the delay on its own, so
            // that moving through images faster than they load does not bring
            // the popup up.
            generation: request.map_or(0, |request| {
                usize::try_from(request.0).unwrap_or(usize::MAX)
            }),
            ..PopupView::default()
        })
    }

    fn input_popup_key(&mut self, popup: InputPopup, key: Key, effects: &mut Vec<Effect>) {
        match key.base {
            KeyBase::Named(NamedKey::Escape) => match popup.kind {
                // The conflict is still waiting for its answer.
                InputKind::ConflictRename { source, dest, all } => {
                    self.popup = Some(Popup::Conflict(ConflictPopup::new(source, dest, all)));
                }
                // So is the worker, and without a password it cannot go on.
                InputKind::ArchivePassword {
                    purpose: PasswordPurpose::Operation,
                    ..
                } => self.cancel_operation(effects),
                InputKind::ArchivePassword {
                    purpose: PasswordPurpose::Preview,
                    ..
                } => self.preview_password_refused(effects),
                // The rest just close, a listing's password leaving the pane
                // where it is.
                _ => {}
            },
            KeyBase::Named(NamedKey::Enter) => self.confirm_input(popup, effects),
            _ => self.popup = Some(Popup::Input(popup)),
        }
    }

    fn confirm_input(&mut self, popup: InputPopup, effects: &mut Vec<Effect>) {
        let text = popup.text(0).to_owned();
        let password = popup.text(1).to_owned();
        match popup.kind {
            InputKind::GoToPath { dir } => {
                let text = text.trim();
                if text.is_empty() {
                    return;
                }
                let path = resolve_input(text, &self.home, &dir);
                // A typed path does not climb to an ancestor, so that a typo
                // cannot land somewhere unexpected; startup arguments and a
                // location that vanished do.
                self.resolve(self.active, &path, false, None, effects);
                return;
            }
            InputKind::Rename { .. }
            | InputKind::NewDir { .. }
            | InputKind::NewFile { .. }
            | InputKind::NewText { .. } => {
                self.confirm_name(popup.kind, &text, effects);
                return;
            }
            InputKind::Run { extracted_from } => {
                self.run_line(Command::Run, &text, extracted_from, effects);
                return;
            }
            InputKind::RunCommandLine => {
                self.run_line(Command::RunCommandLine, &text, None, effects);
                return;
            }
            InputKind::ArchivePassword {
                purpose: PasswordPurpose::Operation,
                ..
            } => {
                self.confirm_password(popup, effects);
                return;
            }
            InputKind::ArchivePassword {
                purpose: PasswordPurpose::Preview,
                ..
            } => {
                self.preview_password(popup, effects);
                return;
            }
            InputKind::ArchivePassword {
                purpose: PasswordPurpose::Listing { .. },
                ..
            } => {
                self.listing_password(popup, effects);
                return;
            }
            InputKind::Compress {
                dir, dest, names, ..
            } => {
                self.confirm_compress(dir, dest, names, &text, &password, effects);
                return;
            }
            InputKind::ConflictRename { source, dest, all } => {
                self.confirm_conflict_rename(source, dest, all, text, effects);
                return;
            }
            InputKind::Filter | InputKind::MarkGlob | InputKind::Find { .. } => {}
        }
        let filter = match Filter::parse(&text) {
            Ok(filter) => filter,
            Err(source) => {
                self.log.push(
                    AppError::InvalidPattern {
                        pattern: text,
                        source,
                    }
                    .to_string(),
                );
                return;
            }
        };
        match popup.kind {
            InputKind::Filter => {
                self.active_pane_mut().set_filter(filter);
            }
            InputKind::MarkGlob => {
                if let Some(filter) = filter {
                    self.active_pane_mut().mark_matching(&filter);
                }
            }
            InputKind::Find { dir } => {
                if let Some(filter) = filter {
                    self.start_find(dir, filter, effects);
                }
            }
            _ => {}
        }
    }

    fn confirm_conflict_rename(
        &mut self,
        source: PathBuf,
        dest: PathBuf,
        all: bool,
        name: String,
        effects: &mut Vec<Effect>,
    ) {
        let same = dest
            .file_name()
            .is_some_and(|current| same_name(&current.to_string_lossy(), &name));
        if name.is_empty() || same {
            self.popup = Some(Popup::Conflict(ConflictPopup::new(source, dest, all)));
        } else if let Some(problem) = name_problem(&name, self.os) {
            let error = AppError::BadNewName {
                dir: dest.parent().map(Path::to_path_buf).unwrap_or_default(),
                old: dest
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                new: name,
                reason: problem.reason(),
            };
            self.log.push(error.to_string());
            self.popup = Some(Popup::Conflict(ConflictPopup::new(source, dest, all)));
        } else {
            self.reply(Reply::Rename(name.into()), effects);
        }
    }

    // The one place where a pick reaches the rest of the application; a
    // `Menu` only changes its own popup.
    fn menu(&mut self, popup: Popup, input: MenuInput, effects: &mut Vec<Effect>) {
        match popup {
            Popup::Sort(mut popup) => match menu_input(&mut popup, input, self.popup_rows) {
                Response::Stay => self.popup = Some(Popup::Sort(popup)),
                Response::Pick(sort) => self.active_pane_mut().set_sort(sort),
                Response::Close => {}
            },
            Popup::Compare(mut popup) => match menu_input(&mut popup, input, self.popup_rows) {
                Response::Stay => self.popup = Some(Popup::Compare(popup)),
                Response::Pick(compare) => self.mark_compared(compare),
                Response::Close => {}
            },
            Popup::Choice(mut popup) => {
                let response = menu_input(&mut popup, input, self.popup_rows);
                if response == Response::Stay {
                    self.popup = Some(Popup::Choice(popup));
                    return;
                }
                let confirmed = response == Response::Pick(0);
                match popup.kind {
                    ChoiceKind::DeleteConfirm { dir, names } => {
                        if confirmed {
                            self.start_removal(OperationKind::Delete, dir, names, effects);
                        }
                    }
                    ChoiceKind::QuitDuringOperation { resume } => {
                        if confirmed {
                            self.cancel_and_quit(effects);
                        } else {
                            self.continue_operation(resume);
                        }
                    }
                }
            }
            Popup::Conflict(mut popup) => match menu_input(&mut popup, input, self.popup_rows) {
                Response::Stay => self.popup = Some(Popup::Conflict(popup)),
                Response::Pick(choice) => self.answer_conflict(popup, choice, effects),
                Response::Close => self.reply(Reply::Cancel, effects),
            },
            Popup::List(mut popup) => match menu_input(&mut popup, input, self.popup_rows) {
                Response::Stay => self.popup = Some(Popup::List(popup)),
                Response::Pick(item) => self.pick_list_item(item, effects),
                Response::Close => {}
            },
            Popup::Palette(mut popup) => match menu_input(&mut popup, input, self.popup_rows) {
                Response::Stay => self.popup = Some(Popup::Palette(popup)),
                Response::Pick(command) => self.run_command(command, effects),
                Response::Close => {}
            },
            Popup::Input(_) | Popup::Search(_) | Popup::Rename(_) => self.popup = Some(popup),
        }
    }

    fn mark_compared(&mut self, compare: CompareSpec) {
        self.compare = compare;
        let tolerance = Duration::from_millis(self.config.filelist.mark_compare_tolerance_ms);
        let names = names_to_mark(
            self.active_pane().listing().visible_entries(),
            // A copy collides with what is there whether it is shown or not.
            self.pane(self.active.other()).listing().entries(),
            compare,
            tolerance,
        );
        self.active_pane_mut().add_marks(names);
    }

    fn answer_conflict(
        &mut self,
        popup: ConflictPopup,
        choice: ConflictChoice,
        effects: &mut Vec<Effect>,
    ) {
        let all = popup.all;
        match choice {
            ConflictChoice::Overwrite => self.reply(Reply::Overwrite { all }, effects),
            ConflictChoice::Skip => self.reply(Reply::Skip { all }, effects),
            ConflictChoice::Rename => {
                let text = popup
                    .dest
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let select = last_dot_selection(&text);
                self.popup = Some(Popup::Input(InputPopup::single(
                    InputKind::ConflictRename {
                        source: popup.source,
                        dest: popup.dest,
                        all,
                    },
                    text,
                    select,
                )));
            }
            ConflictChoice::Abort => self.reply(Reply::Cancel, effects),
        }
    }

    fn search_popup_key(&mut self, popup: SearchPopup, key: Key) {
        let matching = self.config.filelist.search_match;
        let pane = &mut self.panes[self.active.index()];
        match key.base {
            KeyBase::Named(NamedKey::Escape) => {
                pane.restore_position(popup.origin_cursor, popup.origin_scroll_top);
                return;
            }
            KeyBase::Named(NamedKey::Enter) => return,
            KeyBase::Named(NamedKey::Down) if !popup.query.is_empty() => {
                pane.search_next(&popup.query, matching);
            }
            KeyBase::Named(NamedKey::Up) if !popup.query.is_empty() => {
                pane.search_prev(&popup.query, matching);
            }
            _ => {}
        }
        self.popup = Some(Popup::Search(popup));
    }

    fn history_list(&self, side: Side, query: String) -> ListPopup {
        let pane = self.pane(side);
        let mut popup = if side == self.active {
            ListPopup::history(side, pane.history(), pane.location().in_archive())
        } else {
            ListPopup::other_history(side, pane.history())
        };
        // An empty query keeps the cursor on the place the pane is at.
        if !query.is_empty() {
            popup.set_query(query);
        }
        popup
    }

    fn pick_list_item(&mut self, item: ListItem, effects: &mut Vec<Effect>) {
        match item.target {
            ListTarget::HistoryPos(pos, path) => {
                // The history may have moved while the list was open; the row
                // then stands for the path shown, not for its position.
                let pane = self.active_pane();
                let history = pane.history();
                if history.items().get(pos) != Some(&path) {
                    self.navigate(
                        self.active,
                        Location::new(path),
                        None,
                        HistoryMove::Visit,
                        effects,
                    );
                } else if pos != history.pos() || pane.location().in_archive() {
                    self.go_to_history(Some((pos, path)), effects);
                }
            }
            ListTarget::Path(path) => {
                self.navigate(
                    self.active,
                    Location::new(path),
                    None,
                    HistoryMove::Visit,
                    effects,
                );
            }
            ListTarget::Entry(path) => {
                if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
                    self.navigate(
                        self.active,
                        Location::new(dir.to_path_buf()),
                        Some(name.to_owned()),
                        HistoryMove::Visit,
                        effects,
                    );
                }
            }
            ListTarget::Drive(letter) => self.switch_drive(letter, effects),
            ListTarget::Encoding(encoding) => self.set_preview_encoding(encoding, effects),
        }
    }
}

// Everything before the last dot, as plain Rename selects, so that both
// Rename popups agree. A leading dot alone does not start an extension.
fn last_dot_selection(name: &str) -> Option<(usize, usize)> {
    name.char_indices()
        .skip(1)
        .filter(|&(_, c)| c == '.')
        .map(|(index, _)| index)
        .last()
        .map(|index| (0, index))
}
