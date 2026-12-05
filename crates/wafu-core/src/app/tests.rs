use std::ffi::OsStr;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::config::{Color, Theme};
use crate::entry::{
    Directory, Entry, EntryKind, LocalDateTime, SpecialKind, TargetKind, Timestamp,
};
use crate::listing::{SortKey, SortSpec};
use crate::pane::InFlight;
use crate::state::{CompareState, PaneState, StateFile};
use crate::test_support::{
    APP_NAME, CONFIG_PATH, HOME, Harness, STATE_PATH, config_file, config_source, config_text, dir,
    file, rows_at, shown, shown_place, special, start_msg, start_msg_with,
};
use crate::view::{ExtensionColor, InputField, ItemKind, RowKind};

mod archives;
mod batch_rename;
mod operations;
mod preview;

const BASE_PATH: &str = "/home/user/.config/wafu/common.toml";
const SAVE_HISTORY: &str = "[filelist]\nsave_history = true\n";

#[test]
fn start_resolves_both_panes_then_watches_and_reads_them() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user", "/tmp");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::WatchConfig(PathBuf::from(CONFIG_PATH)),
            Effect::WatchColorScheme,
            Effect::LoadShellEnv,
            Effect::Resolve {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
                climb: true,
                request: RequestId(1),
            },
            Effect::Resolve {
                side: Side::Right,
                path: PathBuf::from("/tmp"),
                climb: true,
                request: RequestId(2),
            },
        ]
    );
    assert_eq!(harness.view().title, APP_NAME);

    harness.resolve(Side::Left, "/home/user", None);

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: RequestId(3),
            },
        ]
    );
    assert_eq!(harness.view().left.path, "");

    harness.load(Side::Left, vec![file("a")]);

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME}", shown_place("/home/user"))
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
    assert_eq!(harness.history(Side::Left), [shown_place("/home/user")]);
}

#[test]
fn extension_column_includes_the_dot() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.load(
        Side::Left,
        vec![file("a.tar.gz"), file("noext"), dir("conf.d")],
    );

    let view = harness.view();
    let columns: Vec<(&str, &str, &str)> = view
        .left
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row.extension.as_str(), row.marker))
        .collect();
    assert_eq!(
        columns,
        [
            ("..", "", ""),
            ("conf.d", "", "/"),
            ("a.tar", ".gz", ""),
            ("noext", "", ""),
        ]
    );
}

#[test]
fn rows_hide_unprintable_characters_in_the_name_and_the_extension() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.load(Side::Left, vec![file("Icon\r.t\nxt")]);

    let row = &harness.view().left.rows[1];
    assert_eq!(
        (row.name.as_str(), row.extension.as_str()),
        ("Icon?", ".t?xt")
    );
}

#[test]
fn status_line_spells_out_the_cursor_entry_of_the_active_pane() {
    use crate::entry::Permissions;

    let mut harness = Harness::start("/home/user", "/tmp");
    let plain = Entry {
        size: 1234,
        modified: Some(timestamp()),
        permissions: Some(Permissions::Mode(0o644)),
        ..file("a_long_name.txt")
    };
    harness.load(Side::Left, vec![plain]);

    assert_eq!(harness.view().status, "..");

    harness.press("Down");
    assert_eq!(
        harness.view().status,
        "a_long_name.txt | -rw-r--r-- | 1,234 bytes | 2026/01/02 03:04:05"
    );

    harness.press("Tab");
    assert_eq!(harness.view().status, "..");
}

#[test]
fn status_line_spells_out_the_cursor_row_of_a_popup_with_a_list() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Down");

    harness.press("?");
    harness.edit("mark_range");
    assert!(
        harness
            .view()
            .status
            .starts_with(&format!("{}: ", harness.popup_items()[0].label))
    );
    harness.press("Down");
    assert!(
        harness
            .view()
            .status
            .starts_with(&format!("{}: ", harness.popup_items()[1].label))
    );

    harness.edit("no such command");
    assert_eq!(harness.view().status, "");
}

#[test]
fn status_line_follows_a_bookmark_with_its_path_as_written() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[[bookmarks]]\nname = \"Docs\"\npath = \"~/docs\"\n");

    harness.press("J");

    assert_eq!(harness.view().status, "Docs -> ~/docs");
}

#[test]
fn status_line_follows_a_built_in_command_with_its_description() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.press("?");
    harness.edit("swap_panes");

    assert_eq!(
        harness.view().status,
        format!("swap_panes: {}", Command::SwapPanes.description().unwrap())
    );
}

#[test]
fn status_line_follows_an_external_command_with_its_line_as_written() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[commands.term]\ncommand_line = \"wt  -d '{dir}'\\n\"\n");

    harness.press("?");
    harness.edit("$te");

    assert_eq!(harness.view().status, "$term -> wt  -d '{dir}'?");
}

#[test]
fn status_line_names_an_external_command_alone_once_the_configuration_dropped_it() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[commands.term]\ncommand_line = \"wt\"\n");
    harness.press("?");
    harness.edit("$te");

    harness.config("");

    assert_eq!(harness.view().status, "$term");
}

#[test]
fn status_line_is_empty_while_a_list_popup_has_nothing_to_list() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.press("J");

    assert_eq!(harness.view().status, "");
}

#[test]
fn status_line_stays_with_the_pane_under_a_popup_without_a_list() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Down");

    harness.press("?");
    harness.edit("rename");
    harness.press("Enter");

    assert_eq!(harness.view().popup.unwrap().title, "Rename");
    assert_eq!(harness.view().status, "a | -????????? | 0 bytes");
}

#[test]
fn status_line_on_the_parent_row_spells_out_the_directory_itself() {
    use crate::entry::Permissions;

    let mut harness = Harness::start("/home/user", "/tmp");
    let own = Entry {
        modified: Some(timestamp()),
        permissions: Some(Permissions::Mode(0o755)),
        ..dir("user")
    };
    harness.load_directory(
        Side::Left,
        Directory {
            own: Some(own),
            entries: vec![file("a")],
        },
    );

    assert_eq!(
        harness.view().status,
        "../ | drwxr-xr-x | 2026/01/02 03:04:05"
    );
    let row = &harness.view().left.rows[0];
    assert_eq!(
        (
            row.name.as_str(),
            row.marker,
            row.size.as_str(),
            row.modified.as_str()
        ),
        ("..", "/", "", "2026/01/02 03:04:05")
    );
    assert_eq!(row.kind, RowKind::Dir);

    harness.press("Down");
    assert_eq!(harness.view().status, "a | -????????? | 0 bytes");
}

#[test]
fn status_line_hides_unprintable_characters_in_the_name() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("Icon\r")]);

    harness.press("Down");

    assert_eq!(harness.view().status, "Icon? | -????????? | 0 bytes");
}

#[test]
fn stale_reply_is_discarded() {
    let mut harness = Harness::start("/home/user", "/tmp");
    let stale = harness.latest_request(Side::Left);
    harness.press("Enter");

    harness.send(Msg::Io(IoEvent::DirLoaded {
        side: Side::Left,
        request: stale,
        result: Ok(Directory {
            own: None,
            entries: vec![file("stale")],
        }),
    }));

    assert_eq!(harness.names(Side::Left), [".."]);
    assert!(harness.view().popup.is_some_and(|popup| popup.progress));
}

#[test]
fn open_on_parent_row_goes_to_parent() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);

    harness.press("Enter");
    harness.load(Side::Left, vec![]);

    assert_eq!(harness.view().left.path, shown_place("/home"));
}

#[test]
fn go_parent_puts_cursor_on_the_directory_we_came_from() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![]);

    harness.press("Backspace");
    harness.load(Side::Left, vec![dir("other"), dir("user")]);

    assert_eq!(harness.view().left.path, shown_place("/home"));
    assert_eq!(harness.cursor_name(Side::Left), "user");
}

#[test]
fn go_parent_at_root_does_nothing() {
    let mut harness = Harness::start("/", "/tmp");
    harness.load(Side::Left, vec![]);
    harness.take_effects();

    harness.press("Backspace");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn focus_right_and_focus_other_change_the_active_pane_and_title() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Right");
    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.view().right.active);
    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME}", shown_place("/tmp"))
    );

    harness.press("Tab");
    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.view().left.active);
    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME}", shown_place("/home/user"))
    );
}

#[test]
fn cursor_is_shown_only_in_the_active_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Right, vec![file("a")]);

    let view = harness.view();

    assert_eq!(view.left.cursor, Some(0));
    assert_eq!(view.right.cursor, None);
}

#[test]
fn cursor_keys_move_the_cursor_of_the_active_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.viewport(Side::Left, 2);

    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "a");
    harness.press("End");
    assert_eq!(harness.cursor_name(Side::Left), "c");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "..");
    harness.press("Up");
    assert_eq!(harness.cursor_name(Side::Left), "c");
    harness.press("PageUp");
    assert_eq!(harness.cursor_name(Side::Left), "a");
    harness.press("Home");
    assert_eq!(harness.cursor_name(Side::Left), "..");
    harness.press("PageDown");
    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert_eq!(harness.view().left.scroll_top, 2);
}

#[test]
fn navigating_keeps_the_old_listing_until_the_new_one_arrives() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs")]);
    harness.press("Down");
    harness.press("Space");

    harness.press("Enter");

    let view = harness.view();
    assert_eq!(view.left.path, shown_place("/home/user"));
    assert_eq!(
        view.title,
        format!("{} - {APP_NAME}", shown_place("/home/user"))
    );
    assert_eq!(harness.names(Side::Left), ["..", "docs"]);
    assert_eq!(harness.marks(Side::Left), ["docs"]);
    let popup = view.popup.unwrap();
    assert_eq!(popup.title, "Loading");
    assert_eq!(
        popup.message,
        Some(format!("Reading {}", shown("/home/user", "docs")))
    );
    assert!(popup.progress);

    harness.load(Side::Left, vec![file("x")]);

    let view = harness.view();
    assert_eq!(view.left.path, shown("/home/user", "docs"));
    assert_eq!(harness.names(Side::Left), ["..", "x"]);
    assert_eq!(view.left.cursor, Some(0));
    assert!(view.popup.is_none());
    assert_eq!(
        harness.history(Side::Left),
        [shown_place("/home/user"), shown("/home/user", "docs")]
    );
}

#[test]
fn reading_popup_hides_unprintable_characters_in_the_target() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("a\rb")]);
    harness.press("Down");

    harness.press("Enter");

    assert_eq!(
        harness.view().popup.unwrap().message,
        Some(format!("Reading {}", shown("/home/user", "a?b")))
    );
}

#[test]
fn path_hides_unprintable_characters_in_the_location() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("a\rb")]);
    harness.press("Down");
    harness.press("Enter");

    harness.load(Side::Left, vec![]);

    assert_eq!(harness.view().left.path, shown("/home/user", "a?b"));
}

#[test]
fn title_hides_unprintable_characters_in_the_location() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("a\rb")]);
    harness.press("Down");
    harness.press("Enter");

    harness.load(Side::Left, vec![]);

    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME}", shown("/home/user", "a?b"))
    );
}

#[test]
fn keys_and_mouse_are_dropped_while_a_move_is_in_progress() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("Backspace");
    harness.take_effects();

    harness.press("Down");
    harness.press("Space");
    harness.click(Side::Right, 0);

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
    assert_eq!(harness.app().active(), Side::Left);
}

#[test]
fn new_window_is_dropped_while_a_move_is_in_progress() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.take_effects();

    harness.press("Alt+Z");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).loading().is_some());
}

#[test]
fn escape_cancels_a_move_and_stays_put() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Backspace");
    let pending = harness.latest_request(Side::Left);
    harness.take_effects();

    harness.press("Esc");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::CancelRead { request: pending },
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
    assert!(harness.view().popup.is_none());

    // The listing that arrives late belongs to the cancelled move.
    harness.send(Msg::Io(IoEvent::DirLoaded {
        side: Side::Left,
        request: pending,
        result: Ok(Directory {
            own: None,
            entries: vec![dir("user")],
        }),
    }));
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn escape_with_a_modifier_does_not_cancel_a_move() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Backspace");
    harness.take_effects();

    harness.press("Shift+Esc");

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn escape_with_both_panes_moving_cancels_only_the_earliest_move() {
    let mut harness = Harness::start_both_pending(Os::Linux, "/home/user", "/tmp");
    let left = harness.latest_request(Side::Left);
    harness.take_effects();

    harness.press("Esc");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::CancelRead { request: left }]
    );
    assert!(harness.app().pane(Side::Left).loading().is_none());
    assert_eq!(
        harness.view().popup.unwrap().message,
        Some(format!("Reading {}", shown_place("/tmp")))
    );

    harness.load(Side::Right, vec![file("a")]);

    assert_eq!(harness.view().left.path, "");
    assert_eq!(harness.view().right.path, shown_place("/tmp"));
    assert_eq!(harness.names(Side::Right), ["..", "a"]);
    assert!(harness.view().popup.is_none());
}

#[test]
fn escape_cancels_the_move_requested_first_even_when_the_other_pane_moved_on() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user", "/tmp");
    harness.resolve(Side::Left, "/home/user", None);
    let right = harness.latest_resolve(Side::Right);
    assert_eq!(
        harness.view().popup.unwrap().message,
        Some(format!("Reading {}", shown_place("/tmp")))
    );
    harness.take_effects();

    harness.press("Esc");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::CancelRead { request: right }]
    );
    assert!(harness.app().pane(Side::Right).loading().is_none());

    harness.load(Side::Left, vec![file("a")]);

    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.view().right.path, "");
    assert!(harness.view().popup.is_none());
}

#[test]
fn read_error_is_logged_and_the_pane_stays_where_it_was() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Backspace");
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot read {}: permission denied",
            shown_place("/home")
        )]
    );
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
    assert!(matches!(
        harness.app().pane(Side::Left).loading(),
        Some(InFlight::Refresh { .. })
    ));
    assert_eq!(harness.history(Side::Left), [shown_place("/home/user")]);
}

#[test]
fn log_hides_unprintable_characters_in_a_path() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("a\rb")]);
    harness.press("Down");
    harness.press("Enter");

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot read {}: permission denied",
            shown("/home/user", "a?b")
        )]
    );
}

#[test]
fn unbound_key_does_nothing() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("F3");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.view().popup.is_none());
    assert_eq!(harness.log(), Vec::<String>::new());
}

// Marks

#[test]
fn space_marks_and_moves_down_and_the_info_line_counts_marks() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![
            Entry {
                size: 10,
                ..file("a")
            },
            Entry {
                size: 5,
                ..file("b")
            },
            Entry {
                size: 4096,
                ..dir("d")
            },
        ],
    );

    harness.press("Down");
    harness.press("Space");
    harness.press("Space");

    assert_eq!(harness.marks(Side::Left), ["d", "a"]);
    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert_eq!(
        harness.view().left.info,
        ["1 dir 2 files | 1 dir 1 file marked (10 bytes) | sort: name | hidden: off"]
    );
    assert_eq!(
        harness.view().left.marks.as_ref(),
        [false, true, true, false]
    );
}

#[test]
fn shift_space_marks_and_moves_up() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("End");

    harness.press("Shift+Space");

    assert_eq!(harness.marks(Side::Left), ["b"]);
    assert_eq!(harness.cursor_name(Side::Left), "a");
}

#[test]
fn ctrl_space_marks_the_range_from_the_mark_above() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.press("Down");

    harness.press("Ctrl+Space");

    assert_eq!(harness.marks(Side::Left), ["a", "b", "c", "d"]);
}

#[test]
fn ctrl_shift_space_marks_the_range_to_the_mark_below() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.press("End");
    harness.press("Shift+Space");
    harness.press("Home");
    harness.press("Down");

    harness.press("Ctrl+Shift+Space");

    assert_eq!(harness.marks(Side::Left), ["a", "b", "c", "d"]);
}

#[test]
fn invert_marks_with_and_without_directories() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("d"), file("a"), file("b")]);

    harness.press("A");
    assert_eq!(harness.marks(Side::Left), ["a", "b"]);

    harness.press("Shift+A");
    assert_eq!(harness.marks(Side::Left), ["d"]);
}

#[test]
fn mark_glob_adds_matching_files() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![dir("d.png"), file("a.png"), file("b.txt"), file("c.PNG")],
    );
    harness.press("End");
    harness.press("Space");

    harness.press("@");
    assert_eq!(harness.view().popup.unwrap().title, "Mark (glob)");
    harness.edit("*.png");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.marks(Side::Left), ["a.png", "c.PNG"]);
}

#[test]
fn mark_glob_with_empty_text_does_nothing() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);

    harness.press("@");
    harness.press("Enter");

    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn mark_glob_with_an_invalid_pattern_is_logged_and_keeps_the_marks() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.png"), file("b.png")]);
    harness.press("Down");
    harness.press("Space");

    harness.press("@");
    harness.edit("[");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.log().len(), 1);
    assert!(harness.log()[0].starts_with("Cannot use pattern \"[\": "));
    assert_eq!(harness.marks(Side::Left), ["a.png"]);
}

#[test]
fn mark_compare_adds_marks_by_the_picked_condition_and_opens_on_it_next_time() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Right,
        vec![modified("kept", 0), modified("old", 0), modified("same", 0)],
    );
    harness.load(
        Side::Left,
        vec![
            modified("kept", 0),
            modified("missing", 0),
            modified("old", 10_000),
            modified("same", 0),
        ],
    );
    harness.press("Down");
    harness.press("Space");

    harness.press("W");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Mark (compare)");
    assert_eq!(popup.cursor, Some(0));
    harness.press("N");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.marks(Side::Left), ["kept", "missing", "old"]);
    assert_eq!(harness.cursor_name(Side::Left), "missing");
    assert_eq!(harness.log(), Vec::<String>::new());

    harness.press("W");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    assert_eq!(harness.popup_items()[1].label, "Missing or newer *");
}

#[test]
fn mark_compare_matches_the_other_pane_s_hidden_and_filtered_entries_but_marks_only_shown_ones() {
    let mut harness = Harness::start("/home/user", "/tmp");
    let hidden = Entry {
        hidden: true,
        ..file(".h.txt")
    };
    harness.load(Side::Right, vec![hidden.clone(), file("b.txt")]);
    harness.load(
        Side::Left,
        vec![hidden, file("a.txt"), file("b.txt"), file("c.png")],
    );
    harness.press("Right");
    harness.press(":");
    harness.edit("*.png");
    harness.press("Enter");
    harness.press("Left");
    harness.press(".");
    harness.press(":");
    harness.edit("*.txt");
    harness.press("Enter");

    harness.press("W");
    harness.press("M");

    assert_eq!(harness.marks(Side::Left), ["a.txt"]);
    assert!(
        !harness
            .app()
            .pane(Side::Left)
            .is_marked(OsStr::new("c.png"))
    );
}

#[test]
fn mark_compare_uses_the_configured_tolerance() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[filelist]\nmark_compare_tolerance_ms = 0\n");
    harness.load(Side::Right, vec![modified("a", 0)]);
    harness.load(Side::Left, vec![modified("a", 1)]);

    harness.press("W");
    harness.press("N");

    assert_eq!(harness.marks(Side::Left), ["a"]);
}

#[test]
fn mark_compare_without_a_location_on_the_other_pane_is_logged() {
    let mut harness = right_pane_without_a_place();

    harness.press("W");

    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.log(),
        ["Cannot run mark_compare: the other pane has no location"]
    );
}

#[test]
fn cursor_next_mark_and_cursor_prev_mark_move_to_the_nearest_mark_in_their_direction() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.press("Space");
    harness.press("Home");

    harness.press("Ctrl+:");
    assert_eq!(harness.cursor_name(Side::Left), "a");
    harness.press("Down");
    harness.press("Ctrl+*");
    assert_eq!(harness.cursor_name(Side::Left), "a");
}

#[test]
fn marks_are_dropped_on_navigation_and_do_not_come_back() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs"), file("a")]);
    harness.press("End");
    harness.press("Space");
    harness.press("Home");
    harness.press("Down");

    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());

    harness.press("Backspace");
    harness.load(Side::Left, vec![dir("docs"), file("a")]);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
}

// Display settings

#[test]
fn toggle_hidden_shows_hidden_entries_and_clears_marks() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![
            file("a"),
            Entry {
                hidden: true,
                ..file(".b")
            },
        ],
    );
    harness.press("Down");
    harness.press("Space");

    harness.press(".");

    assert_eq!(harness.names(Side::Left), ["..", ".b", "a"]);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
    assert_eq!(harness.cursor_name(Side::Left), "a");
    assert!(harness.view().left.info[0].ends_with("hidden: on"));
}

#[test]
fn filter_popup_applies_a_glob_and_shows_it_in_the_info_line() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("d.txt"), file("a.png"), file("b.txt")]);

    harness.press(":");
    let popup = harness.view().popup.unwrap();
    assert_eq!(
        (
            popup.title.as_str(),
            popup.fields.first().map(|field| field.text.as_str())
        ),
        ("Filter", Some(""))
    );
    harness.edit("*.png");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.names(Side::Left), ["..", "d.txt", "a.png"]);
    assert!(harness.view().left.info[0].ends_with("filter: *.png"));
}

#[test]
fn info_line_hides_unprintable_characters_in_the_filter() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a\rb")]);
    harness.press(":");
    harness.edit("a\r*");

    harness.press("Enter");

    assert!(harness.view().left.info[0].ends_with("filter: a?*"));
}

#[test]
fn filter_popup_starts_with_the_current_pattern() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.png")]);
    harness.press(":");
    harness.edit("*.png");
    harness.press("Enter");

    harness.press(":");

    assert_eq!(
        harness
            .view()
            .popup
            .unwrap()
            .fields
            .first()
            .map(|field| field.text.as_str()),
        Some("*.png")
    );
}

#[test]
fn clear_filter_restores_the_listing_and_clears_marks() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.png"), file("b.txt")]);
    harness.press(":");
    harness.edit("*.png");
    harness.press("Enter");
    harness.press("Down");
    harness.press("Space");

    harness.press("*");

    assert_eq!(harness.names(Side::Left), ["..", "a.png", "b.txt"]);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
    assert_eq!(harness.app().pane(Side::Left).filter(), None);
}

#[test]
fn empty_filter_text_clears_the_filter() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.png"), file("b.txt")]);
    harness.press(":");
    harness.edit("*.png");
    harness.press("Enter");

    harness.press(":");
    harness.edit("");
    harness.press("Enter");

    assert_eq!(harness.names(Side::Left), ["..", "a.png", "b.txt"]);
}

#[test]
fn escape_closes_the_filter_popup_without_applying() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.png"), file("b.txt")]);

    harness.press(":");
    harness.edit("*.png");
    harness.press("Esc");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.names(Side::Left), ["..", "a.png", "b.txt"]);
}

// Sort popup

#[test]
fn sort_popup_shows_the_draft_and_letters_confirm_immediately() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("b.txt"), file("a.zip")]);

    harness.press("S");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Sort");
    assert_eq!(popup.fields, Vec::new());
    let items = harness.popup_items();
    assert_eq!(items.len(), 9);
    assert_eq!(items[0].label, "Name *");
    assert_eq!(items[1].label, "Extension");
    assert_eq!(items[4].kind, ItemKind::Separator);
    assert_eq!(popup.cursor, Some(0));

    harness.press("E");

    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.app().pane(Side::Left).sort().key,
        SortKey::Extension
    );
    assert_eq!(harness.names(Side::Left), ["..", "b.txt", "a.zip"]);
}

#[test]
fn sort_popup_toggles_stay_open_until_enter_on_the_current_key() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);

    harness.press("S");
    harness.press("D");
    assert!(harness.popup().is_some());
    assert_eq!(harness.popup_items()[5].kind, ItemKind::Check(true));
    assert_eq!(harness.view().popup.unwrap().cursor, Some(0));
    assert_eq!(harness.names(Side::Left), ["..", "a", "b"]);

    harness.press("Enter");
    assert_eq!(harness.popup(), None);
    assert_eq!(harness.names(Side::Left), ["..", "b", "a"]);
}

#[test]
fn a_popup_ignores_keys_with_a_modifier() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("S");
    let popup = harness.popup().cloned();

    for key in ["Shift+Enter", "Ctrl+Esc", "Alt+Down"] {
        harness.press(key);
        assert_eq!(harness.popup().cloned(), popup);
    }
}

#[test]
fn sort_popup_escape_discards_and_keys_do_not_reach_the_list() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("Down");

    harness.press("S");
    harness.press("D");
    harness.press("Space");
    harness.press("Esc");

    assert_eq!(harness.popup(), None);
    assert!(!harness.app().pane(Side::Left).sort().descending);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
    assert_eq!(harness.cursor_name(Side::Left), "a");
}

// Search

#[test]
fn search_moves_the_cursor_as_the_text_grows_and_refuses_misses() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![file("apple"), file("banana"), file("berry")],
    );

    harness.press("F");
    assert_eq!(harness.view().popup.unwrap().title, "Search");
    harness.edit("b");
    assert_eq!(harness.cursor_name(Side::Left), "banana");
    harness.edit("be");
    assert_eq!(harness.cursor_name(Side::Left), "berry");

    harness.edit("bez");
    assert_eq!(
        harness
            .view()
            .popup
            .unwrap()
            .fields
            .first()
            .map(|field| field.text.as_str()),
        Some("be")
    );
    assert_eq!(harness.cursor_name(Side::Left), "berry");
}

#[test]
fn search_finds_the_text_inside_a_name() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("apple"), file("banana")]);

    harness.press("F");
    harness.edit("nan");

    assert_eq!(harness.cursor_name(Side::Left), "banana");
}

#[test]
fn search_matches_only_the_start_of_a_name_when_configured() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[filelist]\nsearch_match = \"start\"\n");
    harness.load(Side::Left, vec![file("xa"), file("ab"), file("ya")]);

    harness.press("F");
    harness.edit("a");
    assert_eq!(harness.cursor_name(Side::Left), "ab");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "ab");
    harness.press("Up");

    assert_eq!(harness.cursor_name(Side::Left), "ab");
}

#[test]
fn search_arrows_move_between_matches_and_enter_keeps_the_cursor() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a1"), file("a2"), file("b")]);

    harness.press("F");
    harness.edit("a");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "a2");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "a1");
    harness.press("Up");
    assert_eq!(harness.cursor_name(Side::Left), "a2");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.cursor_name(Side::Left), "a2");
}

#[test]
fn search_escape_restores_the_cursor_and_scroll() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.viewport(Side::Left, 2);
    harness.press("Down");

    harness.press("F");
    harness.edit("d");
    assert_eq!(harness.view().left.scroll_top, 3);
    harness.press("Esc");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.cursor_name(Side::Left), "a");
    assert_eq!(harness.view().left.scroll_top, 0);
}

#[test]
fn search_emptied_returns_to_the_origin_cursor_and_scroll() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.viewport(Side::Left, 2);
    harness.press("Down");

    harness.press("F");
    harness.edit("d");
    assert_eq!(harness.view().left.scroll_top, 3);
    harness.edit("");

    assert_eq!(harness.cursor_name(Side::Left), "a");
    assert_eq!(harness.view().left.scroll_top, 0);
}

#[test]
fn search_arrows_do_nothing_while_the_text_is_empty() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);

    harness.press("F");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "..");
    harness.press("Up");

    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert!(harness.popup().is_some());
}

#[test]
fn jump_moves_to_the_next_entry_starting_with_the_letter() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("alpha"), file("beta"), file("Bravo")]);

    harness.press("Ctrl+B");
    assert_eq!(harness.cursor_name(Side::Left), "beta");
}

#[test]
fn jump_without_a_match_does_nothing() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("alpha"), file("beta")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Ctrl+Z");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.cursor_name(Side::Left), "alpha");
    assert_eq!(harness.log(), Vec::<String>::new());
}

// Palette

#[test]
fn palette_filters_commands_and_runs_the_selected_one() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Down");
    harness.press("Space");

    harness.press("?");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Palette");
    let labels: Vec<String> = harness
        .popup_items()
        .iter()
        .map(|item| item.label.clone())
        .collect();
    assert!(labels.contains(&"copy".to_owned()));
    assert!(!labels.contains(&"drives".to_owned()));
    assert!(!labels.contains(&"preview_close".to_owned()));
    assert_eq!(popup.cursor, Some(0));

    harness.edit("clear_m");
    let items = harness.popup_items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "clear_marks");
    assert_eq!(items[0].detail, "`");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
}

#[test]
fn palette_lists_the_keys_of_a_command_in_display_order() {
    let mut harness = Harness::start_with_config(
        "/home/user",
        "/tmp",
        "[keys.filelist]\n\"Ctrl+R\" = \"sort\"\n\"Shift+F5\" = \"sort\"\n\"Alt+R\" = \"sort\"\n",
    );

    harness.press("?");
    harness.edit("sort");

    assert_eq!(
        harness.popup_items()[0].detail,
        "Alt+R, Ctrl+R, S, Shift+F5"
    );
}

#[test]
fn a_popup_opened_from_the_palette_has_a_new_generation() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.txt")]);
    harness.press("Down");

    harness.press("?");
    let palette = harness.view().popup.unwrap().generation;
    harness.press("Down");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    assert_eq!(harness.view().popup.unwrap().generation, palette);
    harness.edit("rename");
    assert_eq!(harness.view().popup.unwrap().generation, palette);

    harness.press("Enter");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Rename");
    assert_ne!(popup.generation, palette);
}

#[test]
fn typing_keeps_the_popup_generation_and_reopening_changes_it() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.txt")]);
    harness.press("Down");

    harness.press("R");
    let rename = harness.view().popup.unwrap().generation;
    harness.edit("b.txt");
    assert_eq!(harness.view().popup.unwrap().generation, rename);

    harness.press("Esc");
    harness.press("R");
    assert_ne!(harness.view().popup.unwrap().generation, rename);
}

// Log and layout

#[test]
fn log_scroll_range_follows_the_log_height_from_the_start() {
    let mut harness = Harness::start("/a/b/c/d/e/f/g/h", "/tmp");
    for _ in 0..6 {
        harness.press("Backspace");
        harness.fail_load(Side::Left, "boom");
    }
    assert_eq!(harness.view().log_rows, 6);
    assert_eq!(harness.view().log.scroll_top, 1);

    harness.press("Alt+Up");
    assert_eq!(harness.view().log.scroll_top, 0);
    harness.press("Alt+Down");
    harness.press("Alt+Down");
    assert_eq!(harness.view().log.scroll_top, 2);
    harness.press("Shift+Up");
    assert_eq!(harness.view().log.scroll_top, 1);
}

#[test]
fn log_keys_scroll_and_clear() {
    let mut harness = Harness::start("/a/b/c/d/e", "/tmp");
    for _ in 0..4 {
        harness.press("Alt+Down");
    }
    for _ in 0..3 {
        harness.press("Backspace");
        harness.fail_load(Side::Left, "boom");
    }
    assert_eq!(harness.view().log.lines.len(), 4);
    assert_eq!(harness.view().log.scroll_top, 2);

    harness.press("Shift+Up");
    assert_eq!(harness.view().log.scroll_top, 1);
    harness.press("Shift+PageUp");
    assert_eq!(harness.view().log.scroll_top, 0);
    harness.press("Shift+PageDown");
    assert_eq!(harness.view().log.scroll_top, 2);
    harness.press("Shift+Up");
    harness.press("Shift+Down");
    assert_eq!(harness.view().log.scroll_top, 2);
    harness.press("Shift+Home");
    assert_eq!(harness.view().log.scroll_top, 0);
    harness.press("Shift+End");
    assert_eq!(harness.view().log.scroll_top, 2);

    harness.press("?");
    harness.edit("log_clear");
    harness.press("Enter");
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn clearing_the_log_is_another_generation_of_lines() {
    let mut harness = Harness::start("/a", "/tmp");
    let before = harness.view().log.generation;

    harness.press("?");
    harness.edit("log_clear");
    harness.press("Enter");

    assert_ne!(harness.view().log.generation, before);
}

#[test]
fn a_long_line_while_following_settles_at_the_end_within_two_rounds_of_measuring() {
    let mut harness = log_of_seven();
    harness.measure(rows_at(40));

    harness.press("Backspace");
    harness.fail_load(Side::Left, &"x".repeat(150));

    assert!(harness.measure(rows_at(40)) <= 2);
    let view = harness.view();
    assert_eq!(view.log.scroll_top, view.log.lines.len() - 2);
}

#[test]
fn narrowing_the_log_settles_at_the_end_within_two_rounds_of_measuring() {
    let mut harness = log_of_seven();
    harness.press("Backspace");
    harness.fail_load(Side::Left, &"x".repeat(150));
    harness.measure(rows_at(40));

    assert!(harness.measure(rows_at(20)) <= 2);

    let view = harness.view();
    assert_eq!(view.log.scroll_top, view.log.lines.len() - 1);
}

#[test]
fn the_log_reports_its_end_for_the_scrollbar() {
    let mut harness = log_of_seven();
    harness.send(Msg::LogLineRows {
        reports: vec![(6, 2)],
    });

    assert_eq!(harness.view().log.end, 2);
}

#[test]
fn layout_keys_change_the_split_and_log_height_within_bounds() {
    let mut harness = Harness::start("/home/user", "/tmp");
    assert_eq!(harness.view().split_percent, 50);
    assert_eq!(harness.view().log_rows, 6);

    harness.press("Alt+Left");
    assert_eq!(harness.view().split_percent, 45);
    for _ in 0..20 {
        harness.press("Alt+Right");
    }
    assert_eq!(harness.view().split_percent, 90);
    for _ in 0..30 {
        harness.press("Alt+Left");
    }
    assert_eq!(harness.view().split_percent, 10);

    harness.press("Alt+Up");
    assert_eq!(harness.view().log_rows, 7);
    for _ in 0..40 {
        harness.press("Alt+Down");
    }
    assert_eq!(harness.view().log_rows, 1);
    for _ in 0..40 {
        harness.press("Alt+Up");
    }
    assert_eq!(harness.view().log_rows, 30);
}

#[test]
fn divider_drags_snap_to_the_key_steps_within_bounds() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.send(Msg::Mouse(MouseInput::SplitTo { percent: 37 }));
    assert_eq!(harness.view().split_percent, 35);
    harness.send(Msg::Mouse(MouseInput::SplitTo { percent: 38 }));
    assert_eq!(harness.view().split_percent, 40);
    harness.send(Msg::Mouse(MouseInput::SplitTo { percent: 0 }));
    assert_eq!(harness.view().split_percent, 10);
    harness.send(Msg::Mouse(MouseInput::SplitTo { percent: 255 }));
    assert_eq!(harness.view().split_percent, 90);

    harness.send(Msg::Mouse(MouseInput::LogRowsTo { rows: 12 }));
    assert_eq!(harness.view().log_rows, 12);
    harness.send(Msg::Mouse(MouseInput::LogRowsTo { rows: 0 }));
    assert_eq!(harness.view().log_rows, 1);
    harness.send(Msg::Mouse(MouseInput::LogRowsTo { rows: 100 }));
    assert_eq!(harness.view().log_rows, 30);
}

// Reload and watching

#[test]
fn reload_reads_again_without_emptying_and_the_cursor_follows_the_entry() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.press("End");
    harness.take_effects();

    harness.press(",");

    assert_eq!(harness.names(Side::Left), ["..", "a", "b", "c"]);
    harness.load(Side::Left, vec![file("c"), file("d"), file("e")]);
    assert_eq!(harness.cursor_name(Side::Left), "c");
    assert_eq!(harness.app().pane(Side::Left).cursor(), 1);
}

#[test]
fn reload_watches_the_place_again_and_reads_it() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press(",");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn reload_during_a_reload_watches_again_and_reads_again_after_it_finishes() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press(",");
    harness.take_effects();

    harness.press(",");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Watch {
            side: Side::Left,
            path: PathBuf::from("/home/user"),
        }]
    );
    assert!(harness.app().pane(Side::Left).reload_pending());

    harness.load(Side::Left, vec![file("a")]);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ReadDir {
            side: Side::Left,
            location: Location::new(PathBuf::from("/home/user")),
            passwords: Passwords::default(),
            request: harness.latest_request(Side::Left),
        }]
    );
}

#[test]
fn reload_lets_keys_and_mouse_through_without_a_progress_popup() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);

    harness.press(",");

    assert!(harness.view().popup.is_none());
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "a");
    harness.click(Side::Left, 2);
    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert!(harness.app().pane(Side::Left).loading().is_some());
}

#[test]
fn change_in_the_watched_directory_reloads_it() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("End");
    harness.press("Space");
    harness.take_effects();

    harness.changed(Side::Left);

    let effects = harness.take_effects();
    assert_eq!(
        effects,
        vec![Effect::ReadDir {
            side: Side::Left,
            location: Location::new(PathBuf::from("/home/user")),
            passwords: Passwords::default(),
            request: harness.latest_request(Side::Left),
        }]
    );
    harness.load(Side::Left, vec![file("a"), file("c")]);
    assert_eq!(harness.names(Side::Left), ["..", "a", "c"]);
    assert_eq!(harness.cursor_name(Side::Left), "c");
    assert_eq!(harness.marks(Side::Left), Vec::<String>::new());
}

#[test]
fn change_of_a_stale_path_is_ignored() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![]);
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::LocationChanged {
        side: Side::Left,
        path: PathBuf::from("/somewhere/else"),
    }));

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn change_during_a_move_is_applied_after_it_finishes() {
    let mut harness = Harness::start_both_pending(Os::Linux, "/home/user", "/tmp");
    harness.take_effects();

    // The watch already points at the target, so the change names it.
    harness.send(Msg::Io(IoEvent::LocationChanged {
        side: Side::Left,
        path: PathBuf::from("/home/user"),
    }));
    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).reload_pending());

    harness.load(Side::Left, vec![file("a")]);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ReadDir {
            side: Side::Left,
            location: Location::new(PathBuf::from("/home/user")),
            passwords: Passwords::default(),
            request: RequestId(5),
        }]
    );
    assert!(!harness.app().pane(Side::Left).reload_pending());
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
}

#[test]
fn a_failed_watch_of_the_location_shows_unwatched_without_a_log_line() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);

    harness.send(Msg::Io(IoEvent::WatchFailed {
        side: Side::Left,
        path: PathBuf::from("/home/user"),
    }));

    assert!(harness.view().left.unwatched);
    assert!(!harness.view().right.unwatched);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn a_failed_watch_of_another_place_does_not_show_unwatched() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);

    harness.send(Msg::Io(IoEvent::WatchFailed {
        side: Side::Left,
        path: PathBuf::from("/home/user/sub"),
    }));

    assert!(!harness.view().left.unwatched);
}

#[test]
fn a_failed_watch_of_the_target_shows_once_the_pane_moves_there() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Backspace");

    harness.send(Msg::Io(IoEvent::WatchFailed {
        side: Side::Left,
        path: PathBuf::from("/home"),
    }));
    harness.load(Side::Left, vec![dir("user")]);

    assert!(harness.view().left.unwatched);
}

#[test]
fn reload_forgets_a_failed_watch() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.send(Msg::Io(IoEvent::WatchFailed {
        side: Side::Left,
        path: PathBuf::from("/home/user"),
    }));

    harness.press(",");

    assert!(!harness.view().left.unwatched);
}

#[test]
fn moving_forgets_a_failed_watch() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.send(Msg::Io(IoEvent::WatchFailed {
        side: Side::Left,
        path: PathBuf::from("/home/user"),
    }));
    harness.press("Backspace");
    harness.load(Side::Left, vec![dir("user")]);

    harness.press("Enter");
    harness.load(Side::Left, vec![file("a")]);

    assert!(!harness.view().left.unwatched);
}

// Mouse

#[test]
fn click_activates_the_pane_and_moves_the_cursor() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Right, vec![file("a"), file("b")]);

    harness.click(Side::Right, 2);

    assert_eq!(harness.app().active(), Side::Right);
    assert_eq!(harness.cursor_name(Side::Right), "b");
    assert_eq!(harness.view().right.cursor, Some(2));
}

#[test]
fn click_past_the_last_row_only_activates_the_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Right, vec![file("a")]);

    harness.click(Side::Right, 5);

    assert_eq!(harness.app().active(), Side::Right);
    assert_eq!(harness.cursor_name(Side::Right), "..");
}

#[test]
fn double_click_opens_the_row() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs")]);

    harness.double_click(Side::Left, 1);
    harness.load(Side::Left, vec![]);

    assert_eq!(harness.view().left.path, shown("/home/user", "docs"));
}

#[test]
fn double_click_past_the_last_row_only_activates_the_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Right, vec![dir("docs")]);
    harness.click(Side::Right, 1);
    harness.press("Tab");
    harness.take_effects();

    harness.double_click(Side::Right, 5);

    assert_eq!(harness.app().active(), Side::Right);
    assert_eq!(harness.cursor_name(Side::Right), "docs");
    assert_eq!(harness.view().right.path, shown_place("/tmp"));
    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME}", shown_place("/tmp"))
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn right_click_moves_the_cursor_only() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs")]);
    harness.take_effects();

    harness.send(Msg::Mouse(MouseInput::RightClick {
        side: Side::Left,
        row: 1,
    }));

    assert_eq!(harness.cursor_name(Side::Left), "docs");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn wheel_scrolls_without_moving_the_cursor_and_a_key_brings_it_back() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.viewport(Side::Left, 2);

    harness.wheel(Side::Left, 3);
    assert_eq!(harness.view().left.scroll_top, 3);
    assert_eq!(harness.view().left.cursor, Some(0));

    harness.press("F3");
    assert_eq!(harness.view().left.scroll_top, 0);
}

#[test]
fn wheel_on_the_inactive_pane_is_not_undone_by_keys() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Right,
        vec![file("a"), file("b"), file("c"), file("d")],
    );
    harness.viewport(Side::Right, 2);

    harness.wheel(Side::Right, 2);
    harness.press("Down");

    assert_eq!(harness.view().right.scroll_top, 2);
    assert_eq!(harness.app().active(), Side::Left);
}

#[test]
fn scrollbar_drag_scrolls_without_moving_the_cursor() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c"), file("d")]);
    harness.viewport(Side::Left, 2);

    harness.scroll_to(Side::Left, 2);

    assert_eq!(harness.view().left.scroll_top, 2);
    assert_eq!(harness.view().left.cursor, Some(0));
}

#[test]
fn wheel_over_the_log_scrolls_it() {
    let mut harness = Harness::start("/a/b/c/d/e", "/tmp");
    for _ in 0..4 {
        harness.press("Alt+Down");
    }
    for _ in 0..3 {
        harness.press("Backspace");
        harness.fail_load(Side::Left, "boom");
    }
    assert_eq!(harness.view().log.scroll_top, 2);

    harness.send(Msg::Mouse(MouseInput::LogWheel { rows: -3 }));
    assert_eq!(harness.view().log.scroll_top, 0);
    harness.send(Msg::Mouse(MouseInput::LogWheel { rows: 1 }));
    assert_eq!(harness.view().log.scroll_top, 1);
    assert_eq!(harness.view().left.scroll_top, 0);
}

#[test]
fn scrollbar_drag_over_the_log_scrolls_it_and_stops_following_the_tail() {
    let mut harness = Harness::start("/a/b/c/d/e", "/tmp");
    for _ in 0..4 {
        harness.press("Alt+Down");
    }
    for _ in 0..3 {
        harness.press("Backspace");
        harness.fail_load(Side::Left, "boom");
    }
    assert_eq!(harness.view().log.scroll_top, 2);

    harness.send(Msg::Mouse(MouseInput::LogScrollTo { top: 1 }));
    assert_eq!(harness.view().log.scroll_top, 1);
    harness.press("Backspace");
    harness.fail_load(Side::Left, "boom");
    assert_eq!(harness.view().log.scroll_top, 1);
}

#[test]
fn mouse_is_ignored_while_a_popup_is_open() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);

    harness.press("S");
    harness.click(Side::Left, 2);

    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert!(harness.popup().is_some());
}

#[test]
fn a_popup_row_click_moves_the_cursor_only() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.press("S");
    harness.popup_click(6);

    assert_eq!(harness.view().popup.unwrap().cursor, Some(6));
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));
}

#[test]
fn a_popup_row_double_click_runs_the_row() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.press("S");
    harness.popup_double_click(6);
    assert_eq!(harness.view().popup.unwrap().cursor, Some(6));
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(false));

    harness.popup_double_click(1);
    assert_eq!(harness.popup(), None);
    let sort = harness.app().pane(Side::Left).sort();
    assert_eq!(sort.key, SortKey::Extension);
    assert!(!sort.dirs_first);
}

#[test]
fn the_popup_wheel_scrolls_the_list_without_moving_the_cursor() {
    let mut harness = many_bookmarks();

    harness.popup_wheel(3);
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (3, Some(0)));
    harness.popup_wheel(100);
    assert_eq!(harness.view().popup.unwrap().scroll_top, 15);
    harness.popup_wheel(-100);
    assert_eq!(harness.view().popup.unwrap().scroll_top, 0);

    harness.popup_wheel(3);
    harness.press("Down");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (1, Some(1)));
}

#[test]
fn the_popup_list_keeps_the_cursor_in_view() {
    let mut harness = many_bookmarks();

    harness.press("Up");
    assert_eq!(harness.view().popup.unwrap().scroll_top, 15);
    harness.send(Msg::PopupRows { rows: 2 });
    assert_eq!(harness.view().popup.unwrap().scroll_top, 18);
    harness.send(Msg::PopupRows { rows: 30 });
    assert_eq!(harness.view().popup.unwrap().scroll_top, 0);
    harness.send(Msg::PopupRows { rows: 5 });
    harness.press("Down");
    assert_eq!(harness.view().popup.unwrap().scroll_top, 0);
}

#[test]
fn the_first_report_of_its_rows_places_the_popup_list_anew() {
    let mut harness = many_bookmarks();
    harness.press("End");
    for _ in 0..5 {
        harness.press("Up");
    }
    assert_eq!(harness.view().popup.unwrap().scroll_top, 14);

    harness.send(Msg::PopupRows { rows: 8 });
    assert_eq!(harness.view().popup.unwrap().scroll_top, 7);
    harness.send(Msg::PopupRows { rows: 10 });
    assert_eq!(harness.view().popup.unwrap().scroll_top, 7);
}

#[test]
fn a_report_of_no_rows_leaves_the_rows_of_the_popup_list_as_they_were() {
    let mut harness = many_bookmarks();
    harness.press("Esc");
    harness.send(Msg::PopupRows { rows: 0 });

    harness.press("J");
    harness.press("End");

    assert_eq!(harness.view().popup.unwrap().scroll_top, 15);
}

#[test]
fn the_page_keys_move_the_popup_list_and_its_cursor_by_the_visible_rows() {
    let mut harness = many_bookmarks();
    harness.press("Down");

    harness.press("PageDown");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (5, Some(6)));
    harness.press("PageUp");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (0, Some(1)));
}

#[test]
fn the_page_keys_keep_the_popup_list_in_range_at_its_ends() {
    let mut harness = many_bookmarks();

    harness.press("End");
    harness.press("PageDown");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (15, Some(19)));
    harness.press("Home");
    harness.popup_wheel(10);
    harness.press("PageUp");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (0, Some(0)));
}

#[test]
fn filtering_the_palette_scrolls_back_to_the_top() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.send(Msg::PopupRows { rows: 5 });
    harness.press("?");
    harness.press("Up");
    assert!(harness.view().popup.unwrap().scroll_top > 0);

    harness.edit("mark");

    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (0, Some(0)));

    harness.edit("jump");
    harness.popup_wheel(24);
    let popup = harness.view().popup.unwrap();
    assert!(popup.scroll_top > 0);
    let rows = popup.items.unwrap().len();

    harness.edit("jump_");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.items.unwrap().len(), rows);
    assert_eq!((popup.scroll_top, popup.cursor), (0, Some(0)));
}

#[test]
fn filtering_the_history_scrolls_back_to_the_top() {
    let state = StateFile {
        left: PaneState {
            history: (0..20).map(|i| PathBuf::from(format!("/h{i}"))).collect(),
            history_pos: None,
            ..PaneState::default()
        },
        ..StateFile::default()
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/h19"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/h19", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    harness.send(Msg::PopupRows { rows: 5 });
    harness.press("H");
    harness.popup_wheel(3);
    assert_eq!(harness.view().popup.unwrap().scroll_top, 3);

    harness.edit("h");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.items.unwrap().len(), 20);
    assert_eq!((popup.scroll_top, popup.cursor), (0, Some(0)));
}

// Navigation

#[test]
fn start_with_a_file_argument_opens_its_parent_with_the_cursor_on_it() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user/notes.txt", "/tmp");

    harness.resolve(Side::Left, "/home/user", Some("notes.txt"));
    harness.load(Side::Left, vec![file("a"), file("notes.txt")]);

    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.cursor_name(Side::Left), "notes.txt");
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn start_with_nothing_existing_falls_back_to_home() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/nowhere", "/tmp");
    harness.take_effects();

    harness.fail_resolve(Side::Left);

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: not available; opened /home/user",
            shown_place("/nowhere")
        )]
    );
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from(HOME),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from(HOME)),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn start_at_an_unreadable_directory_looks_above_it() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/secret", "/tmp");
    harness.resolve(Side::Left, "/secret", None);
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Resolve {
            side: Side::Left,
            path: PathBuf::from("/"),
            climb: true,
            request: harness.latest_resolve(Side::Left),
        }]
    );
}

#[test]
fn start_at_an_unreadable_root_falls_back_to_home() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/", "/tmp");
    harness.resolve(Side::Left, "/", None);
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.log(),
        [
            format!("Cannot read {}: permission denied", shown_place("/")),
            format!(
                "Cannot open {}: not available; opened /home/user",
                shown_place("/")
            ),
        ]
    );
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from(HOME),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from(HOME)),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn start_at_an_unreadable_home_stops_looking() {
    let mut harness = Harness::start_unresolved(Os::Linux, HOME, "/tmp");
    harness.resolve(Side::Left, HOME, None);
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).loading().is_none());
}

#[test]
fn start_folds_dot_dot_in_the_path_before_resolving_it() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user/sub/..", "/tmp");

    assert!(harness.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::Resolve { side: Side::Left, path, .. } if path == Path::new("/home/user")
    )));
}

#[test]
fn a_move_to_a_drive_with_nothing_on_it_stays_put() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Ctrl+Right");
    harness.drives(&['D']);
    harness.take_effects();

    harness.fail_resolve(Side::Left);

    assert_eq!(harness.log(), ["Cannot open D:\\: not available"]);
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
    assert!(harness.view().popup.is_none());
}

#[test]
fn go_back_and_forward_move_without_recording_and_stop_at_an_end() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![]);
    assert_eq!(
        harness.history(Side::Left),
        [shown_place("/home/user"), shown("/home/user", "docs")]
    );
    harness.take_effects();

    harness.press("Ctrl+Shift+Left");
    let effects = harness.take_effects();
    assert_eq!(
        effects,
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, vec![dir("docs")]);
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    // Moving through the history does not restore the cursor.
    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert_eq!(harness.history(Side::Left).len(), 2);
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);
    harness.take_effects();

    harness.press("Ctrl+Shift+Right");
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown("/home/user", "docs"));
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 1);
    harness.take_effects();

    harness.press("Ctrl+Shift+Right");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn go_back_skips_a_place_that_cannot_be_read_keeping_it_in_the_history() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Ctrl+Shift+Left");
    harness.take_effects();

    harness.fail_load(Side::Left, "gone");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);
    assert_eq!(
        harness.history(Side::Left),
        [
            shown_place("/home/user"),
            shown_place("/home"),
            shown_place("/")
        ]
    );
    assert_eq!(
        harness.log(),
        [format!("Cannot read {}: gone", shown_place("/home"))]
    );
}

#[test]
fn go_back_with_nothing_readable_to_the_oldest_keeps_the_place_and_position() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Ctrl+Shift+Left");
    harness.fail_load(Side::Left, "gone");

    harness.fail_load(Side::Left, "gone");

    assert_eq!(harness.view().left.path, shown_place("/"));
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 2);
    assert!(matches!(
        harness.app().pane(Side::Left).loading(),
        Some(InFlight::Refresh { .. })
    ));
}

#[test]
fn clear_history_keeps_only_the_current_place_of_both_panes() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Tab");
    harness.press("Backspace");
    harness.load(Side::Right, vec![]);
    harness.take_effects();

    harness.press("Alt+H");

    assert_eq!(harness.history(Side::Left), [shown_place("/home")]);
    assert_eq!(harness.history(Side::Right), [shown_place("/")]);
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), ["Cleared the history of both panes"]);
}

#[test]
fn clear_history_logs_when_only_one_pane_has_history() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);

    harness.press("Alt+H");

    assert_eq!(harness.log(), ["Cleared the history of both panes"]);
}

#[test]
fn clear_history_logs_nothing_when_there_is_nothing_to_clear() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.press("Alt+H");

    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn history_popup_lists_newest_first_and_narrows_to_what_is_typed() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("/");
    harness.load(Side::Left, vec![]);
    harness.take_effects();

    harness.press("H");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "History (left)");
    assert_eq!(
        harness.popup_labels(),
        [
            format!("{} *", shown_place("/")),
            shown_place("/home"),
            shown_place("/home/user")
        ]
    );
    assert_eq!(popup.fields, [InputField::new(String::new())]);
    assert_eq!(popup.cursor, Some(0));

    // Picking the current place just closes the popup.
    harness.press("Enter");
    assert_eq!(harness.popup(), None);
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("H");
    harness.edit("user");
    assert_eq!(harness.popup_labels(), [shown_place("/home/user")]);
    assert_eq!(harness.view().popup.unwrap().cursor, Some(0));
    harness.press("Enter");
    assert_eq!(harness.popup(), None);
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.history(Side::Left).len(), 3);
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);

    harness.press("H");
    harness.press("Esc");
    assert_eq!(harness.popup(), None);
}

#[test]
fn history_popup_switches_to_the_other_pane_with_tab_keeping_the_query() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Tab");
    harness.press("Backspace");
    harness.load(Side::Right, vec![]);
    harness.press("Ctrl+Shift+Left");
    harness.load(Side::Right, vec![]);
    harness.press("Tab");
    harness.press("H");
    assert_eq!(
        harness.popup_labels(),
        [format!("{} *", shown_place("/home/user"))]
    );

    harness.press("Tab");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "History (right)");
    assert_eq!(
        harness.popup_labels(),
        [shown_place("/"), shown_place("/tmp")]
    );
    assert_eq!(popup.cursor, Some(1));

    harness.edit("tmp");
    harness.press("Tab");
    assert_eq!(harness.view().popup.unwrap().title, "History (left)");
    assert_eq!(harness.popup_labels(), Vec::<String>::new());
    harness.press("Tab");
    assert_eq!(harness.popup_labels(), [shown_place("/tmp")]);
}

#[test]
fn tab_to_a_history_of_the_same_length_keeps_the_cursor_in_view() {
    let places = |prefix: &str| -> Vec<PathBuf> {
        (0..20)
            .map(|i| PathBuf::from(format!("/{prefix}{i}")))
            .collect()
    };
    let state = StateFile {
        left: PaneState {
            history: places("l"),
            history_pos: Some(2),
            ..PaneState::default()
        },
        right: PaneState {
            history: places("r"),
            history_pos: Some(2),
            ..PaneState::default()
        },
        ..StateFile::default()
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/l2"),
        Some("/r2"),
        config_source(SAVE_HISTORY),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/l2", None);
    harness.resolve(Side::Right, "/r2", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    assert_eq!(harness.history(Side::Left).len(), 20);
    assert_eq!(harness.history(Side::Right).len(), 20);
    harness.send(Msg::PopupRows { rows: 5 });

    harness.press("H");
    let popup = harness.view().popup.unwrap();
    assert_eq!((popup.scroll_top, popup.cursor), (13, Some(17)));

    harness.press("Tab");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "History (right)");
    let cursor = popup.cursor.unwrap();
    assert!(
        (popup.scroll_top..popup.scroll_top + 5).contains(&cursor),
        "cursor row {cursor} is outside the rows shown from {}",
        popup.scroll_top
    );
}

#[test]
fn history_popup_visits_a_place_of_the_other_pane_in_the_active_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("H");
    harness.press("Tab");

    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/tmp"));
    assert_eq!(harness.view().right.path, shown_place("/tmp"));
    assert_eq!(
        harness.history(Side::Left),
        [shown_place("/home/user"), shown_place("/tmp")]
    );
    assert_eq!(harness.history(Side::Right), [shown_place("/tmp")]);
}

#[test]
fn history_popup_hides_unprintable_characters_in_the_places() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("a\rb")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![]);

    harness.press("H");

    assert_eq!(
        harness.popup_labels(),
        [
            format!("{} *", shown("/home/user", "a?b")),
            shown_place("/home/user")
        ]
    );
}

#[test]
fn history_popup_visits_a_place_that_left_its_position_while_open() {
    let mut harness = back_to_b_with_the_history_open();
    harness.vanish(Side::Left, "/", vec![]);
    assert_eq!(
        harness.history(Side::Left),
        ["/a".to_owned(), "/b".to_owned(), shown_place("/")]
    );

    harness.press("Up");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/c"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/c")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/c"));
    assert_eq!(
        harness.history(Side::Left),
        [
            "/a".to_owned(),
            "/b".to_owned(),
            shown_place("/"),
            shown_place("/c")
        ]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 3);
}

#[test]
fn history_popup_moves_to_the_row_that_was_current_once_the_history_moved_on() {
    let mut harness = back_to_b_with_the_history_open();
    harness.vanish(Side::Left, "/", vec![]);

    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/b"));
    assert_eq!(
        harness.history(Side::Left),
        ["/a".to_owned(), "/b".to_owned(), shown_place("/")]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 1);
}

#[test]
fn history_popup_stays_put_when_the_place_picked_cannot_be_read() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("Backspace");
    harness.load(Side::Left, vec![]);
    harness.press("H");
    harness.press("Down");
    harness.press("Enter");
    harness.take_effects();

    harness.fail_load(Side::Left, "gone");

    assert_eq!(harness.view().left.path, shown_place("/"));
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 2);
    assert!(matches!(
        harness.app().pane(Side::Left).loading(),
        Some(InFlight::Refresh { .. })
    ));
}

#[test]
fn go_to_path_starts_with_the_current_path_and_expands_the_input() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Shift+J");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Go to path");
    assert_eq!(popup.fields[0].text, shown_place("/home/user"));

    harness.edit("~/docs");
    harness.press("Enter");

    let docs = PathBuf::from(HOME).join("docs");
    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Resolve {
            side: Side::Left,
            path: docs.clone(),
            climb: false,
            request: harness.latest_resolve(Side::Left),
        }]
    );

    harness.resolve(Side::Left, &docs.to_string_lossy(), None);

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: docs.clone(),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(docs),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn go_to_path_resolves_relative_input_from_the_place_the_popup_was_opened_in() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![dir("docs")]);
    harness.take_effects();
    harness.press("Shift+J");
    harness.vanish(Side::Left, "/home", vec![dir("user")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("docs");
    harness.press("Enter");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Resolve { path, .. }] if *path == PathBuf::from("/home/user").join("docs")
    ));
}

#[test]
fn go_to_path_to_a_file_in_the_current_place_rereads_it_with_the_cursor_on_the_file() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.txt"), file("b.txt")]);
    harness.take_effects();

    harness.press("Shift+J");
    harness.edit("/home/user/b.txt");
    harness.press("Enter");
    harness.take_effects();
    harness.resolve(Side::Left, "/home/user", Some("b.txt"));

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::new(PathBuf::from("/home/user"))
    ));

    harness.load(Side::Left, vec![file("a.txt"), file("b.txt")]);

    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    assert_eq!(harness.history(Side::Left), [shown_place("/home/user")]);
}

#[test]
fn go_to_path_with_blank_input_just_closes() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Shift+J");
    harness.edit("   ");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn go_to_path_to_a_missing_place_logs_an_error_and_stays() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Shift+J");
    harness.edit("/nowhere");
    harness.press("Enter");
    harness.take_effects();
    harness.fail_resolve(Side::Left);

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {MAIN_SEPARATOR}nowhere: does not exist"
        )]
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn sync_commands_copy_the_location_across() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Shift+O");
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Right,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Right,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Right),
            },
        ]
    );
    harness.press("Esc");

    harness.press("O");
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/tmp"));
    assert_eq!(harness.view().right.path, shown_place("/tmp"));
    assert_eq!(
        harness.history(Side::Left),
        [shown_place("/home/user"), shown_place("/tmp")]
    );
}

#[test]
fn swap_panes_exchanges_the_locations_and_keeps_the_active_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Right");
    harness.take_effects();

    harness.press("?");
    harness.edit("swap_panes");
    harness.press("Enter");

    let effects = harness.take_effects();
    assert_eq!(
        effects,
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/tmp"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/tmp")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
            Effect::Watch {
                side: Side::Right,
                path: PathBuf::from("/home/user"),
            },
            Effect::ReadDir {
                side: Side::Right,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Right),
            },
        ]
    );
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/tmp"));
    assert_eq!(harness.view().right.path, shown_place("/home/user"));
    assert_eq!(harness.app().active(), Side::Right);
    assert_eq!(
        harness.history(Side::Right),
        [shown_place("/tmp"), shown_place("/home/user")]
    );
}

#[test]
fn sync_to_other_does_nothing_when_the_other_pane_has_no_place() {
    let mut harness = right_pane_without_a_place();

    harness.press("O");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn swap_panes_does_nothing_when_a_pane_has_no_place() {
    let mut harness = right_pane_without_a_place();

    harness.press("?");
    harness.edit("swap_panes");
    harness.take_effects();
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn moving_gives_a_pane_without_a_place_its_place_and_history() {
    let mut harness = right_pane_without_a_place();
    harness.press("Right");

    harness.press("~");
    harness.load(Side::Right, vec![file("a")]);

    assert_eq!(harness.view().right.path, shown_place(HOME));
    assert_eq!(harness.names(Side::Right), ["..", "a"]);
    assert_eq!(harness.history(Side::Right), [shown_place(HOME)]);
}

#[test]
fn a_vanished_place_is_left_for_the_nearest_ancestor() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.take_effects();

    harness.changed(Side::Left);
    let read = harness.latest_request(Side::Left);
    harness.fail_load(Side::Left, "No such file or directory");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home/user")),
                passwords: Passwords::default(),
                request: read,
            },
            Effect::Resolve {
                side: Side::Left,
                path: PathBuf::from("/home/user"),
                climb: true,
                request: harness.latest_resolve(Side::Left),
            },
        ]
    );
    assert_eq!(harness.names(Side::Left), ["..", "a"]);

    harness.resolve(Side::Left, "/home", None);

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: not available; opened /home",
            shown_place("/home/user")
        )]
    );
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from("/home"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from("/home")),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home"));
    assert_eq!(
        harness.history(Side::Left),
        [shown_place("/home/user"), shown_place("/home")]
    );
}

#[test]
fn a_vanished_place_without_an_ancestor_is_left_for_home() {
    let mut harness = Harness::start("/mnt/usb", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.changed(Side::Left);
    harness.fail_load(Side::Left, "No such file or directory");
    harness.take_effects();

    harness.fail_resolve(Side::Left);

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: not available; opened /home/user",
            shown_place("/mnt/usb")
        )]
    );
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from(HOME),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from(HOME)),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn a_failed_reload_of_a_place_that_still_exists_only_logs() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.changed(Side::Left);
    harness.fail_load(Side::Left, "permission denied");
    harness.take_effects();

    harness.resolve(Side::Left, "/home/user", None);

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot read {}: permission denied",
            shown_place("/home/user")
        )]
    );
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Watch {
            side: Side::Left,
            path: PathBuf::from("/home/user"),
        }]
    );
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
    assert_eq!(harness.names(Side::Left), ["..", "a"]);
    assert!(harness.view().popup.is_none());
}

#[test]
fn a_vanished_place_whose_ancestor_cannot_be_read_looks_further_up() {
    let mut harness = Harness::start("/srv/data/proj", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.changed(Side::Left);
    harness.fail_load(Side::Left, "No such file or directory");
    harness.resolve(Side::Left, "/srv/data", None);
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Resolve {
            side: Side::Left,
            path: PathBuf::from("/srv"),
            climb: true,
            request: harness.latest_resolve(Side::Left),
        }]
    );
}

#[test]
fn a_vanished_place_with_no_readable_home_to_fall_back_to_stops_looking() {
    let mut harness = Harness::start("/srv/data/proj", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.changed(Side::Left);
    harness.fail_load(Side::Left, "No such file or directory");
    harness.fail_resolve(Side::Left);
    harness.take_effects();

    harness.fail_load(Side::Left, "permission denied");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Watch {
            side: Side::Left,
            path: PathBuf::from("/srv/data/proj"),
        }]
    );
    assert!(harness.app().pane(Side::Left).loading().is_none());
}

#[test]
fn opening_a_broken_link_logs_an_error() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![Entry {
            kind: EntryKind::Symlink { target: None },
            ..file("dead")
        }],
    );
    harness.press("Down");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: the symbolic link is broken",
            shown("/home/user", "dead")
        )]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn opening_a_special_file_logs_an_error() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![special("fifo", SpecialKind::Fifo)]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: not a regular file",
            shown("/home/user", "fifo")
        )]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn opening_a_special_file_as_an_archive_logs_an_error() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![special("sock", SpecialKind::Socket)]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+V");

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: not a regular file",
            shown("/home/user", "sock")
        )]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn bookmarks_popup_shows_names_and_picks_by_key() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config(
        "[[bookmarks]]\nname = \"Docs\"\npath = \"/usr\"\n[[bookmarks]]\nname = \"Var\"\npath = \"/var\"\nkey = \"V\"\n",
    );
    harness.take_effects();

    harness.press("J");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Bookmarks");
    assert_eq!(popup.fields, []);
    assert_eq!(popup.note, None);
    assert_eq!(harness.popup_labels(), ["Docs", "Var"]);
    assert_eq!(popup.cursor, Some(0));

    harness.press("Up");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));

    harness.press("V");
    assert_eq!(harness.popup(), None);
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/var"));
}

#[test]
fn bookmarks_popup_expands_tilde() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[[bookmarks]]\nname = \"Docs\"\npath = \"~/docs\"\n");
    harness.take_effects();

    harness.press("J");
    harness.press("Enter");

    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown(HOME, "docs"));
}

#[test]
fn bookmarks_popup_takes_a_relative_path_from_the_directory_of_the_configuration_file() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[[bookmarks]]\nname = \"R\"\npath = \"work\"\n");
    harness.take_effects();

    harness.press("J");
    harness.press("Enter");

    assert_eq!(
        last_read_base(&mut harness, Side::Left),
        Some(Path::new(CONFIG_PATH).parent().unwrap().join("work"))
    );
}

#[test]
fn empty_bookmarks_popup_says_so_and_enter_closes_it() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("J");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.message, None);
    assert_eq!(popup.note, Some("No bookmarks".to_owned()));
    assert_eq!(popup.items, None);
    assert_eq!(popup.cursor, None);

    harness.press("Enter");
    assert_eq!(harness.popup(), None);
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn drive_commands_bound_by_the_configuration_log_on_other_systems() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[keys.filelist]\n\"L\" = \"drives\"\n\"Ctrl+Left\" = \"go_prev_drive\"\n");
    harness.take_effects();

    harness.press("L");
    harness.press("Ctrl+Left");

    assert_eq!(
        harness.log()[1..],
        [
            "Cannot run drives: available only on Windows",
            "Cannot run go_prev_drive: available only on Windows"
        ]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn drives_popup_lists_the_letters_and_picks_by_letter() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    harness.press("L");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ListDrives {
            request: harness.latest_drives(),
        }]
    );

    harness.drives(&['D', 'C']);
    assert!(harness.app().pane(Side::Left).loading().is_none());
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Drives");
    assert_eq!(popup.fields, []);
    assert_eq!(harness.popup_labels(), ["C:\\", "D:\\"]);

    harness.press("D");
    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Resolve {
            side: Side::Left,
            path: PathBuf::from("D:\\"),
            climb: true,
            request: harness.latest_resolve(Side::Left),
        }]
    );
}

#[test]
fn go_next_drive_and_go_prev_drive_without_a_current_drive_go_to_the_ends() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    harness.press("Ctrl+Right");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ListDrives {
            request: harness.latest_drives(),
        }]
    );
    harness.drives(&['C', 'D']);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Resolve { path, .. }] if path == &PathBuf::from("C:\\")
    ));
    harness.press("Esc");
    harness.load(Side::Left, Vec::new());
    harness.take_effects();

    harness.press("Ctrl+Left");
    harness.drives(&['C', 'D']);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ListDrives { .. }, Effect::Resolve { path, .. }] if path == &PathBuf::from("D:\\")
    ));

    harness.press("Esc");
    harness.load(Side::Left, Vec::new());
    harness.take_effects();
    harness.press("Ctrl+Right");
    harness.drives(&[]);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ListDrives {
            request: harness.latest_drives(),
        }]
    );
}

#[test]
fn listing_drives_holds_the_active_pane_and_shows_a_progress_popup() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.take_effects();

    harness.press("L");
    harness.take_effects();
    harness.press("Down");
    harness.press("Ctrl+Right");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().left.cursor, Some(0));
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Loading");
    assert_eq!(popup.message, Some("Listing drives".to_owned()));
    assert!(popup.progress);
}

#[test]
fn escape_while_listing_drives_drops_the_letters_that_arrive_later() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    harness.press("L");
    harness.take_effects();
    harness.press("Esc");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).loading().is_none());
    assert!(harness.view().popup.is_none());

    harness.drives(&['C', 'D']);

    assert!(harness.view().popup.is_none());

    harness.press("Ctrl+Right");
    harness.press("Esc");
    harness.take_effects();
    harness.drives(&['C', 'D']);

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home/user"));
}

#[test]
fn a_change_while_listing_drives_is_read_once_the_list_arrives() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    harness.press("L");
    harness.changed(Side::Left);
    harness.take_effects();

    harness.drives(&['C']);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
}

#[test]
fn listing_drives_during_a_reload_reads_again_once_the_list_arrives() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.changed(Side::Left);
    let reload = harness.latest_request(Side::Left);
    harness.take_effects();

    harness.press("L");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::CancelRead { request: reload },
            Effect::ListDrives {
                request: harness.latest_drives(),
            },
        ]
    );

    harness.drives(&['C']);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
    assert_eq!(harness.popup_labels(), ["C:\\"]);
}

#[test]
fn browse_opens_the_dialog_at_the_directory_of_the_active_pane() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("Tab");
    harness.take_effects();

    harness.press("B");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::PickDirectory {
            dir: PathBuf::from("/tmp"),
            request: harness.latest_browse(),
        }]
    );
}

#[test]
fn a_directory_picked_in_the_dialog_is_resolved_without_climbing() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("B");
    harness.take_effects();

    let picked = PathBuf::from("/tmp").join("docs");
    harness.pick(Some(picked.clone()));

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Resolve {
            side: Side::Left,
            path: picked,
            climb: false,
            request: harness.latest_resolve(Side::Left),
        }]
    );
}

#[test]
fn a_cancelled_dialog_does_nothing_and_logs_nothing() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("B");
    harness.take_effects();

    harness.pick(None);

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).loading().is_none());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn keys_are_ignored_while_the_dialog_is_open_and_no_popup_shows() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("B");
    harness.take_effects();

    harness.press("Down");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().left.cursor, Some(0));
    assert!(harness.view().popup.is_none());
}

#[test]
fn a_change_while_the_dialog_is_open_is_read_once_it_closes() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.press("B");
    harness.changed(Side::Left);
    harness.take_effects();

    harness.pick(None);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
}

#[test]
fn escape_while_the_dialog_is_open_frees_the_app_and_drops_the_later_pick() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.press("B");
    harness.take_effects();

    let stale = harness.latest_browse();

    harness.press("Esc");
    harness.press("Down");

    assert_eq!(harness.view().left.cursor, Some(1));

    harness.press("B");
    harness.take_effects();
    harness.send(Msg::Io(IoEvent::DirectoryPicked {
        request: stale,
        path: Some(PathBuf::from("/tmp")),
    }));

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn tree_commands_open_the_tree_from_their_root_and_only_the_desktop_selects_the_directory() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    for (key, root, selected) in [
        ("T", TreeRoot::Desktop, Some(PathBuf::from("/home/user"))),
        ("Shift+T", TreeRoot::Network, None),
        ("Ctrl+Shift+T", TreeRoot::Linux, None),
    ] {
        harness.press(key);

        assert_eq!(
            harness.take_effects(),
            vec![Effect::PickDirectoryInTree {
                root,
                selected,
                request: harness.latest_browse(),
            }],
            "{key}"
        );
        harness.pick(None);
    }
}

#[test]
fn tree_commands_bound_by_the_configuration_log_on_other_systems() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config(
        "[keys.filelist]\n\"T\" = \"browse_tree\"\n\"Shift+T\" = \"browse_network\"\n\"Ctrl+Shift+T\" = \"browse_linux\"\n",
    );
    harness.take_effects();

    harness.press("T");
    harness.press("Shift+T");
    harness.press("Ctrl+Shift+T");

    assert_eq!(
        harness.log()[1..],
        [
            "Cannot run browse_tree: available only on Windows",
            "Cannot run browse_network: available only on Windows",
            "Cannot run browse_linux: available only on Windows"
        ]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn browse_linux_without_wsl_logs_it_and_frees_the_pane() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.press("Ctrl+Shift+T");
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::TreeRootFailed {
        request: harness.latest_browse(),
        root: TreeRoot::Linux,
        error: TreeRootError::NoWsl,
    }));

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.app().pane(Side::Left).loading().is_none());
    assert_eq!(
        harness.log(),
        ["Cannot run browse_linux: WSL is not installed"]
    );
}

#[test]
fn a_tree_root_that_cannot_be_found_logs_the_command_and_the_error() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.press("Shift+T");
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::TreeRootFailed {
        request: harness.latest_browse(),
        root: TreeRoot::Network,
        error: TreeRootError::Failed(IoError::new("Access is denied.")),
    }));

    assert_eq!(
        harness.log(),
        ["Cannot run browse_network: Access is denied."]
    );
}

#[test]
fn a_stale_tree_root_failure_is_ignored() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.press("Ctrl+Shift+T");
    let stale = harness.latest_browse();
    harness.press("Esc");
    harness.press("Ctrl+Shift+T");
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::TreeRootFailed {
        request: stale,
        root: TreeRoot::Linux,
        error: TreeRootError::NoWsl,
    }));

    assert!(harness.app().pane(Side::Left).loading().is_some());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[cfg(windows)]
#[test]
fn drive_switching_wraps_and_remembers_the_last_place_on_each_drive() {
    let mut harness = Harness::start_on(Os::Windows, r"C:\Users\me", r"D:\");
    harness.take_effects();

    // Already on C, so nothing happens.
    harness.press("L");
    harness.drives(&['C', 'D']);
    harness.take_effects();
    assert_eq!(harness.view().popup.unwrap().cursor, Some(0));
    harness.press("C");
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("Ctrl+Left");
    harness.drives(&['C', 'D']);
    harness.resolve(Side::Left, r"D:\", None);
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, r"D:\");
    harness.take_effects();

    harness.press("Ctrl+Right");
    harness.drives(&['C', 'D']);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ListDrives { .. }, Effect::Resolve { path, .. }] if path == &PathBuf::from(r"C:\Users\me")
    ));
}

#[test]
fn size_format_applies_to_the_rows_on_reload_and_not_to_the_marked_total() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![
            Entry {
                size: 1_234_567,
                ..file("a")
            },
            Entry {
                size: 512,
                ..file("b")
            },
        ],
    );
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    assert_eq!(harness.view().left.rows[1].size, "1234567");
    assert!(harness.view().left.info[0].contains("1 file marked (1,234,567 bytes)"));

    harness.config("[filelist]\nsize_format = \"comma\"\n");
    assert_eq!(harness.view().style.size_sample, "000,000,000");
    assert_eq!(harness.view().left.rows[1].size, "1,234,567");
    assert_eq!(harness.view().left.rows[2].size, "512");
}

#[test]
fn info_uses_two_lines_splits_the_info_on_reload() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);

    harness.config("[filelist]\ninfo_uses_two_lines = true\n");

    assert_eq!(
        harness.view().left.info,
        ["1 file", "sort: name | hidden: off"]
    );
}

#[test]
fn column_widths_apply_to_the_samples_and_the_rows_on_reload() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![Entry {
            size: 1_234_567,
            ..file("a")
        }],
    );

    harness.config("[filelist]\nsize_digits = 5\nextension_chars = 2\nmin_name_chars = 3\n");

    let style = &harness.view().style;
    assert_eq!(style.size_sample, "00000");
    assert_eq!(style.extension_sample, ".00");
    assert_eq!(style.name_sample, "000");
    assert_eq!(harness.view().left.rows[1].size, "1.2M");
}

#[test]
fn time_format_applies_to_the_sample_and_the_rows_on_reload() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![Entry {
            modified: Some(timestamp()),
            ..file("a")
        }],
    );

    harness.config("[filelist]\ntime_shows_full_year = false\ntime_shows_seconds = false\n");

    assert_eq!(harness.view().style.time_sample, "00/00/00 00:00");
    assert_eq!(harness.view().left.rows[1].modified, "26/01/02 03:04");
}

#[test]
fn reloading_extension_colors_recolors_the_rows_already_shown() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a.zip")]);
    assert_eq!(
        harness.view().left.rows[1].extension_color,
        ExtensionColor::default()
    );

    harness.config("[colors.dark.extensions]\nzip = \"#ff8080\"\n");

    assert_eq!(
        harness.view().left.rows[1].extension_color,
        ExtensionColor {
            light: None,
            dark: Some(Color::new(0xff, 0x80, 0x80)),
        }
    );
}

#[test]
fn rows_carry_the_kind_of_their_entry_for_coloring() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.load(
        Side::Left,
        vec![Entry {
            kind: EntryKind::Symlink {
                target: Some(TargetKind::Dir),
            },
            ..file("l")
        }],
    );

    let kinds: Vec<RowKind> = harness
        .view()
        .left
        .rows
        .iter()
        .map(|row| row.kind)
        .collect();
    assert_eq!(kinds, [RowKind::File, RowKind::Link]);
}

#[test]
fn rows_carry_whether_their_entry_is_hidden_for_dimming() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(
        Side::Left,
        vec![
            file("a"),
            Entry {
                hidden: true,
                ..file(".b")
            },
        ],
    );

    harness.press(".");

    let hidden: Vec<bool> = harness
        .view()
        .left
        .rows
        .iter()
        .map(|row| row.hidden)
        .collect();
    assert_eq!(hidden, [false, true, false]);
}

#[test]
fn start_takes_paths_from_the_arguments_then_the_state_then_home() {
    let state = StateFile {
        left: PaneState {
            path: Some(PathBuf::from("/saved/left")),
            ..PaneState::default()
        },
        right: PaneState::default(),
        ..StateFile::default()
    };
    let harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/arg"),
        None,
        config_source(""),
        Ok(Some(state.clone())),
    ));

    let resolves: Vec<PathBuf> = harness
        .app()
        .pane(Side::Left)
        .loading()
        .into_iter()
        .chain(harness.app().pane(Side::Right).loading())
        .filter_map(|in_flight| match in_flight {
            InFlight::Resolve { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(resolves, [PathBuf::from("/arg"), PathBuf::from(HOME)]);

    let mut saved = Harness::start_from(start_msg_with(
        Os::Linux,
        None,
        None,
        config_source(""),
        Ok(Some(state)),
    ));
    assert!(matches!(
        saved.app().pane(Side::Left).loading(),
        Some(InFlight::Resolve { path, .. }) if path == &PathBuf::from("/saved/left")
    ));
    saved.resolve(Side::Left, "/saved/left", None);
    saved.load(Side::Left, vec![]);
    assert_eq!(saved.history(Side::Left), [shown_place("/saved/left")]);
}

#[test]
fn start_prefers_the_saved_display_state_and_falls_back_to_the_defaults() {
    let state = StateFile {
        left: PaneState {
            sort: Some("size".to_owned()),
            descending: Some(true),
            dirs_first: Some(false),
            ignore_case: Some(false),
            natural: Some(true),
            show_hidden: Some(true),
            history: vec![PathBuf::from("/a"), PathBuf::from("/b")],
            history_pos: Some(0),
            ..PaneState::default()
        },
        right: PaneState {
            sort: Some("no such key".to_owned()),
            ..PaneState::default()
        },
        compare: CompareState::default(),
        window: None,
        split_percent: Some(95),
        log_rows: Some(0),
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);

    let left = harness.app().pane(Side::Left);
    assert_eq!(
        left.sort(),
        SortSpec {
            key: SortKey::Size,
            descending: true,
            dirs_first: false,
            ignore_case: false,
            natural: true,
        }
    );
    assert!(left.show_hidden());
    // The start-up visit follows the restored position.
    assert_eq!(
        harness.history(Side::Left),
        ["/a".to_owned(), shown_place("/home/user")]
    );
    let right = harness.app().pane(Side::Right);
    assert_eq!(right.sort(), SortSpec::default());
    assert!(!right.show_hidden());
    let view = harness.view();
    assert_eq!(view.split_percent, 90);
    assert_eq!(view.log_rows, 1);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn start_restores_the_compare_settings() {
    let mut harness = start_with_compare(CompareState {
        condition: Some("different".to_owned()),
        include_dirs: Some(false),
        ignore_case: Some(false),
    });

    harness.press("W");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.cursor, Some(2));
    let items = harness.popup_items();
    assert_eq!(items[4].kind, ItemKind::Check(false));
    assert_eq!(items[5].kind, ItemKind::Check(false));
}

#[test]
fn start_takes_the_default_compare_settings_for_missing_and_unknown_ones() {
    let mut harness = start_with_compare(CompareState {
        condition: Some("bogus".to_owned()),
        include_dirs: None,
        ignore_case: None,
    });

    harness.press("W");

    assert_eq!(harness.view().popup.unwrap().cursor, Some(0));
    let items = harness.popup_items();
    assert_eq!(items[4].kind, ItemKind::Check(true));
    assert_eq!(items[5].kind, ItemKind::Check(true));
}

#[test]
fn start_without_a_saved_history_position_continues_from_the_newest_place() {
    let state = StateFile {
        left: PaneState {
            history: vec![PathBuf::from("/a"), PathBuf::from("/b")],
            history_pos: None,
            ..PaneState::default()
        },
        ..StateFile::default()
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);

    assert_eq!(
        harness.history(Side::Left),
        ["/a".to_owned(), "/b".to_owned(), shown_place("/home/user")]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 2);
}

#[test]
fn start_keeps_only_the_newest_saved_places_within_max_history() {
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source("[filelist]\nmax_history = 2\nsave_history = true\n"),
        Ok(Some(saved_history(&["/a", "/b", "/c"]))),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);

    assert_eq!(
        harness.history(Side::Left),
        ["/c".to_owned(), shown_place("/home/user")]
    );
}

#[test]
fn start_without_save_history_leaves_out_the_saved_history() {
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(""),
        Ok(Some(saved_history(&["/a", "/b"]))),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);

    assert_eq!(harness.history(Side::Left), [shown_place("/home/user")]);
}

#[test]
fn an_inherited_instance_restores_the_saved_history_without_save_history() {
    let Msg::Start(mut start) = start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(""),
        Ok(Some(saved_history(&["/a", "/b"]))),
    ) else {
        unreachable!()
    };
    start.inherited = true;
    let mut harness = Harness::start_from(Msg::Start(start));
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);

    assert_eq!(
        harness.history(Side::Left),
        ["/a".to_owned(), "/b".to_owned(), shown_place("/home/user")]
    );
}

#[test]
fn start_logs_the_version_and_then_a_created_configuration() {
    let harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        ConfigSource::Created,
        Ok(None),
    ));

    let lines: Vec<String> = harness
        .view()
        .log
        .lines
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        lines,
        [
            format!("Started wafu {}", env!("CARGO_PKG_VERSION")),
            format!("Created {CONFIG_PATH}")
        ]
    );
}

#[test]
fn start_logs_an_unreadable_configuration_and_state_file() {
    let harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        ConfigSource::Read(vec![config_file(
            CONFIG_PATH,
            ConfigContent::Unreadable(IoError::new("permission denied")),
        )]),
        Err(StateFile::from_toml("[left\n").unwrap_err()),
    ));

    let log = harness.log();
    assert_eq!(log.len(), 2);
    assert_eq!(
        log[0],
        format!("Cannot read {CONFIG_PATH}: permission denied")
    );
    assert!(log[1].starts_with(&format!("Cannot read {STATE_PATH}: ")));
}

#[test]
fn reloading_the_configuration_changes_keys_and_style() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.config(
        "[colors]\ntheme = \"dark\"\nbogus = 1\n[font]\nsize = 16\n[keys.filelist]\n\"Q\" = \"nop\"\n\"F2\" = \"go_root\"\n",
    );

    assert_eq!(
        harness.log(),
        [
            format!("Config: {CONFIG_PATH}: unknown item colors.bogus"),
            format!("Reloaded {CONFIG_PATH}"),
        ]
    );
    let style = harness.view().style;
    assert_eq!(style.theme, Theme::Dark);
    assert_eq!(style.fonts.filelist.size, 16);
    assert_eq!(harness.marks(Side::Left), ["a"]);

    harness.press("Q");
    assert_eq!(harness.take_effects(), vec![]);
    harness.press("F2");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }] if location.base == Path::new("/")
    ));
}

#[test]
fn reloading_a_lower_max_history_drops_the_oldest_places() {
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(saved_history(&["/a", "/b"]))),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);

    harness.config("[filelist]\nmax_history = 2\n");

    assert_eq!(
        harness.history(Side::Left),
        ["/b".to_owned(), shown_place("/home/user")]
    );
}

#[test]
fn a_history_move_still_loading_follows_the_places_a_reload_drops() {
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(saved_history(&["/a", "/b", "/c"]))),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    harness.press("Ctrl+Shift+Left");

    harness.config("[filelist]\nmax_history = 2\n");
    harness.load(Side::Left, vec![]);

    assert_eq!(
        harness.history(Side::Left),
        ["/c".to_owned(), shown_place("/home/user")]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);
}

#[test]
fn a_history_move_still_loading_becomes_a_visit_when_a_reload_drops_its_place() {
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(saved_history(&["/a", "/b", "/c"]))),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    harness.press("Ctrl+Shift+Left");

    harness.config("[filelist]\nmax_history = 1\n");
    harness.load(Side::Left, vec![]);

    assert_eq!(harness.history(Side::Left), [shown_place("/c")]);
}

#[test]
fn reloading_a_lower_max_lines_drops_the_oldest_log_lines() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("");
    harness.config("");

    harness.config("[log]\nmax_lines = 1\n");

    assert_eq!(harness.log(), [format!("Reloaded {CONFIG_PATH}")]);
}

#[test]
fn an_automatic_theme_follows_the_os_color_scheme_across_reloads() {
    let mut harness = Harness::start("/home/user", "/tmp");
    assert_eq!(harness.view().style.theme, Theme::Auto);

    harness.send(Msg::Io(IoEvent::ColorScheme {
        scheme: ColorScheme::Dark,
    }));
    assert_eq!(harness.view().style.theme, Theme::Dark);

    harness.config("[font]\nsize = 16\n");
    assert_eq!(harness.view().style.theme, Theme::Dark);

    harness.send(Msg::Io(IoEvent::ColorScheme {
        scheme: ColorScheme::Light,
    }));
    assert_eq!(harness.view().style.theme, Theme::Light);
}

#[test]
fn default_fonts_are_the_monospace_family_of_the_os() {
    let harness = Harness::start_on(Os::MacOs, "/Users/user", "/tmp");

    assert_eq!(harness.view().style.fonts.filelist.family, "Menlo");
}

#[test]
fn a_syntax_error_on_reload_keeps_the_previous_configuration() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[colors]\ntheme = \"light\"\n");
    harness.take_effects();

    harness.config("[colors\n");

    let log = harness.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0], format!("Reloaded {CONFIG_PATH}"));
    assert!(log[1].starts_with(&format!("Config: {CONFIG_PATH}:1: ")));
    assert_eq!(harness.view().style.theme, Theme::Light);

    harness.config_files(vec![config_file(
        CONFIG_PATH,
        ConfigContent::Unreadable(IoError::new("gone")),
    )]);
    assert_eq!(harness.log()[2], format!("Cannot read {CONFIG_PATH}: gone"));
    assert_eq!(harness.view().style.theme, Theme::Light);
}

#[test]
fn a_reload_merges_the_configuration_file_over_its_bases() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.config_files(vec![
        config_text(
            BASE_PATH,
            "[colors]\ntheme = \"light\"\n[font]\nsize = 16\n",
        ),
        config_text(
            CONFIG_PATH,
            "extends = \"common.toml\"\n[colors]\ntheme = \"dark\"\n",
        ),
    ]);

    assert_eq!(harness.log(), [format!("Reloaded {CONFIG_PATH}")]);
    let style = harness.view().style;
    assert_eq!(style.theme, Theme::Dark);
    assert_eq!(style.fonts.filelist.size, 16);
}

#[test]
fn a_base_that_cannot_be_read_keeps_the_previous_configuration() {
    let mut harness = theme_light_loaded();

    harness.config_files(vec![
        config_file(
            BASE_PATH,
            ConfigContent::Unreadable(IoError::new("not found")),
        ),
        config_text(CONFIG_PATH, "[colors]\ntheme = \"dark\"\n"),
    ]);

    assert_eq!(
        harness.log()[1..],
        [format!("Cannot read {BASE_PATH}: not found")]
    );
    assert_eq!(harness.view().style.theme, Theme::Light);
}

#[test]
fn a_base_with_a_syntax_error_keeps_the_previous_configuration() {
    let mut harness = theme_light_loaded();

    harness.config_files(vec![
        config_text(BASE_PATH, "\n[colors\n"),
        config_text(CONFIG_PATH, "[colors]\ntheme = \"dark\"\n"),
    ]);

    let log = harness.log();
    assert_eq!(log.len(), 2);
    assert!(log[1].starts_with(&format!("Config: {BASE_PATH}:2: ")));
    assert_eq!(harness.view().style.theme, Theme::Light);
}

#[test]
fn a_cycle_of_extends_keeps_the_previous_configuration() {
    let mut harness = theme_light_loaded();

    harness.config_files(vec![
        config_file(CONFIG_PATH, ConfigContent::Cycle),
        config_text(BASE_PATH, "extends = \"config.toml\"\n"),
        config_text(
            CONFIG_PATH,
            "extends = \"common.toml\"\n[colors]\ntheme = \"dark\"\n",
        ),
    ]);

    assert_eq!(
        harness.log()[1..],
        [format!("Cannot read {CONFIG_PATH}: circular extends")]
    );
    assert_eq!(harness.view().style.theme, Theme::Light);
}

#[test]
fn a_failed_watch_of_a_configuration_file_names_that_file() {
    let mut harness = Harness::start("/home/user", "/tmp");

    harness.send(Msg::Io(IoEvent::ConfigWatchFailed {
        path: PathBuf::from(BASE_PATH),
        error: IoError::new("too many watches"),
    }));

    assert_eq!(
        harness.log(),
        [format!("Cannot watch {BASE_PATH}: too many watches")]
    );
}

#[test]
fn quit_saves_the_state() {
    let mut harness = Harness::start_with_config("/home/user", "/tmp", SAVE_HISTORY);
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Space");
    harness.press("S");
    harness.press("S");
    harness.press("W");
    harness.press("C");
    harness.press("D");
    harness.press("Alt+Right");
    harness.press("Alt+Up");
    harness.take_effects();

    harness.press("Q");

    let state = StateFile {
        left: PaneState {
            path: Some(PathBuf::from("/home/user")),
            sort: Some("size".to_owned()),
            descending: Some(false),
            dirs_first: Some(true),
            ignore_case: Some(true),
            natural: Some(false),
            show_hidden: Some(false),
            history: vec![PathBuf::from("/home/user")],
            history_pos: Some(0),
        },
        right: PaneState {
            path: Some(PathBuf::from("/tmp")),
            sort: Some("name".to_owned()),
            descending: Some(false),
            dirs_first: Some(true),
            ignore_case: Some(true),
            natural: Some(false),
            show_hidden: Some(false),
            history: vec![PathBuf::from("/tmp")],
            history_pos: Some(0),
        },
        compare: CompareState {
            condition: Some("different".to_owned()),
            include_dirs: Some(true),
            ignore_case: Some(false),
        },
        window: None,
        split_percent: Some(55),
        log_rows: Some(7),
    };
    assert_eq!(
        harness.take_effects(),
        vec![Effect::SaveState(state), Effect::Quit]
    );
}

#[test]
fn quit_without_save_history_saves_no_history() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Q");

    let effects = harness.take_effects();
    let [Effect::SaveState(state), Effect::Quit] = effects.as_slice() else {
        panic!("expected SaveState and Quit");
    };
    assert_eq!(state.left.path, Some(PathBuf::from("/home/user")));
    assert_eq!(state.left.history, Vec::<PathBuf>::new());
    assert_eq!(state.left.history_pos, None);
}

#[test]
fn shift_q_quits_without_saving_the_state() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.press("Shift+Q");

    assert_eq!(harness.take_effects(), vec![Effect::Quit]);
}

#[test]
fn closing_the_window_saves_the_state_and_quits() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    harness.send(Msg::CloseRequested);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::SaveState(_), Effect::Quit]
    ));
}

#[test]
fn a_pane_without_a_place_saves_no_path() {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user", "/tmp");
    harness.press("Esc");
    harness.config(SAVE_HISTORY);
    harness.take_effects();

    harness.send(Msg::CloseRequested);

    let effects = harness.take_effects();
    let [Effect::SaveState(state), Effect::Quit] = effects.as_slice() else {
        panic!("expected SaveState and Quit");
    };
    assert_eq!(state.left.path, None);
    assert_eq!(state.left.history, Vec::<PathBuf>::new());
}

#[test]
fn new_window_hands_over_the_state_and_logs_a_failure() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Space");
    harness.take_effects();

    harness.press("Alt+Z");

    let effects = harness.take_effects();
    let [
        Effect::SpawnNewWindow {
            state,
            as_admin: false,
        },
    ] = effects.as_slice()
    else {
        panic!("expected SpawnNewWindow");
    };
    assert_eq!(state.left.path, Some(PathBuf::from("/home/user")));
    assert_eq!(state.right.path, Some(PathBuf::from("/tmp")));
    assert_eq!(state.left.history, [PathBuf::from("/home/user")]);
    assert_eq!(state.window, None);

    harness.send(Msg::Io(IoEvent::Spawned {
        kind: SpawnKind::NewWindow { as_admin: false },
        error: None,
    }));
    assert_eq!(harness.log(), Vec::<String>::new());
    harness.send(Msg::Io(IoEvent::Spawned {
        kind: SpawnKind::NewWindow { as_admin: false },
        error: Some(IoError::new("no exe")),
    }));
    assert_eq!(harness.log(), ["Cannot start a new window: no exe"]);
}

#[test]
fn new_window_as_admin_hands_over_the_state_on_windows_and_logs_a_failure() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.take_effects();

    harness.press("Alt+Shift+Z");

    let effects = harness.take_effects();
    let [
        Effect::SpawnNewWindow {
            state,
            as_admin: true,
        },
    ] = effects.as_slice()
    else {
        panic!("expected SpawnNewWindow as admin, got {effects:?}");
    };
    assert_eq!(state.left.path, Some(PathBuf::from("/home/user")));

    harness.send(Msg::Io(IoEvent::Spawned {
        kind: SpawnKind::NewWindow { as_admin: true },
        error: Some(IoError::new("cancelled")),
    }));
    assert_eq!(
        harness.log(),
        ["Cannot start a new window as administrator: cancelled"]
    );
}

#[test]
fn new_window_as_admin_bound_by_the_configuration_logs_on_other_systems() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[keys.filelist]\n\"Alt+Shift+Z\" = \"new_window_as_admin\"\n");
    harness.take_effects();

    harness.press("Alt+Shift+Z");

    assert_eq!(
        harness.log()[1..],
        ["Cannot run new_window_as_admin: available only on Windows"]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn the_title_says_when_the_process_is_elevated() {
    let Msg::Start(mut start) = start_msg(Os::Windows, Some("/home/user"), Some("/tmp")) else {
        unreachable!()
    };
    start.elevated = true;
    let mut harness = Harness::start_from(Msg::Start(start));
    assert_eq!(harness.view().title, format!("{APP_NAME} (Administrator)"));

    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, Vec::new());

    assert_eq!(
        harness.view().title,
        format!("{} - {APP_NAME} (Administrator)", shown_place("/home/user"))
    );
}

#[test]
fn external_commands_expand_placeholders_and_report_their_start() {
    let mut harness = Harness::start_on(Os::Windows, "/home/user", "/tmp");
    harness.config(
        "[commands.term]\ncommand_line = \"wt -d {dir} {paths} --other {other_dir}\"\n[keys.filelist]\n\"F2\" = \"$term\"\n",
    );
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("F2");

    let home = PathBuf::from(HOME);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::External("term".to_owned())),
            program: "wt".to_owned(),
            args: vec![
                OsString::from("-d"),
                OsString::from(shown_place(HOME)),
                OsString::from(shown(HOME, "a")),
                OsString::from(shown(HOME, "b")),
                OsString::from("--other"),
                OsString::from(shown_place("/tmp")),
            ],
            cwd: home.clone(),
            extracted_from: None,
        }]
    );

    harness.send(Msg::Io(IoEvent::Spawned {
        kind: SpawnKind::External {
            name: SpawnName::Command(Command::External("term".to_owned())),
            program: "wt".to_owned(),
            args: vec![OsString::from("-d"), OsString::from("a b")],
            extracted_from: None,
        },
        error: None,
    }));
    harness.send(Msg::Io(IoEvent::Spawned {
        kind: SpawnKind::External {
            name: SpawnName::Command(Command::External("term".to_owned())),
            program: "wt".to_owned(),
            args: vec![OsString::from("-d"), OsString::from("a b")],
            extracted_from: Some(Location::archive_root(PathBuf::from("/d/a.zip"), None)),
        },
        error: Some(IoError::new("not found")),
    }));
    assert_eq!(
        harness.log()[1..],
        [
            r#"Started $term: wt -d "a b""#,
            r#"Cannot start $term: wt -d "a b" (extracted from a.zip:/): not found"#
        ]
    );
}

#[test]
fn an_external_command_with_an_empty_placeholder_is_not_started() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config(
        "[commands.pack]\ncommand_line = \"7z a out.zip {marked_paths}\"\n[keys.filelist]\n\"F2\" = \"$pack\"\n",
    );
    harness.load(Side::Left, vec![file("a")]);
    harness.take_effects();

    harness.press("F2");

    assert_eq!(harness.take_effects(), Vec::new());
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot start 7z: {marked_paths} is empty")
    );
}

#[test]
fn programs_wait_for_the_login_shell_environment_in_order() {
    let mut harness = start_with_term(Os::Linux, false, "");
    assert!(harness.take_effects().contains(&Effect::LoadShellEnv));

    harness.press("F2");
    harness.press("Alt+Z");
    assert_eq!(harness.take_effects(), vec![]);

    harness.send(Msg::Io(IoEvent::ShellEnvLoaded { error: None }));

    let effects = harness.take_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::Spawn { .. }, Effect::SpawnNewWindow { .. }]
        ),
        "expected Spawn and then SpawnNewWindow, got {effects:?}"
    );
    assert_eq!(harness.log(), Vec::<String>::new());

    harness.press("F2");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Spawn { .. }]
    ));
}

// On macOS rather than Linux, so that between them the two tests catch a
// condition that names either OS alone.
#[test]
fn failing_to_read_the_login_shell_environment_is_logged_and_releases_the_programs() {
    let mut harness = start_with_term(Os::MacOs, false, "");
    harness.take_effects();
    harness.press("F2");

    harness.send(Msg::Io(IoEvent::ShellEnvLoaded {
        error: Some(IoError::new("timed out")),
    }));

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Spawn { .. }]
    ));
    assert_eq!(
        harness.log(),
        ["Cannot read the login shell's environment: timed out"]
    );
}

#[test]
fn an_inherited_instance_starts_programs_at_once() {
    let mut harness = start_with_term(Os::Linux, true, "");
    assert!(!harness.take_effects().contains(&Effect::LoadShellEnv));

    harness.press("F2");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Spawn { .. }]
    ));
}

#[test]
fn turning_off_use_login_shell_env_starts_programs_at_once() {
    let mut harness = start_with_term(
        Os::Linux,
        false,
        "[programs]\nuse_login_shell_env = false\n",
    );
    assert!(!harness.take_effects().contains(&Effect::LoadShellEnv));

    harness.press("F2");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Spawn { .. }]
    ));
}

#[test]
fn on_windows_programs_start_at_once() {
    let mut harness = start_with_term(Os::Windows, false, "");
    assert!(!harness.take_effects().contains(&Effect::LoadShellEnv));

    harness.press("F2");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Spawn { .. }]
    ));
}

#[test]
fn an_exit_other_than_success_is_logged() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.take_effects();

    let exited = |name, extracted_from, code| {
        Msg::Io(IoEvent::Exited {
            name,
            program: "code".to_owned(),
            args: vec![OsString::from("a.txt")],
            extracted_from,
            code,
        })
    };
    let term = || SpawnName::Command(Command::External("term".to_owned()));
    let place = || Some(Location::archive_root(PathBuf::from("/d/a.zip"), None));

    harness.send(exited(term(), None, Some(0)));
    assert_eq!(harness.log(), Vec::<String>::new());

    harness.send(exited(term(), None, Some(1)));
    harness.send(exited(term(), None, None));
    harness.send(exited(SpawnName::Editor, place(), Some(2)));
    harness.send(exited(SpawnName::Editor, place(), None));
    assert_eq!(
        harness.log(),
        [
            "Command $term exited with status 1: code a.txt",
            "Command $term was terminated by a signal: code a.txt",
            "Editor exited with status 2: code a.txt (extracted from a.zip:/)",
            "Editor was terminated by a signal: code a.txt (extracted from a.zip:/)"
        ]
    );
}

#[test]
fn external_commands_run_from_the_palette() {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[commands.term]\ncommand_line = \"wt {paths}\"\n");
    harness.take_effects();

    harness.press("?");
    harness.edit("$te");
    assert_eq!(harness.popup_labels(), ["$term"]);
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::External("term".to_owned())),
            program: "wt".to_owned(),
            args: vec![OsString::from(shown("/home", "user"))],
            cwd: PathBuf::from(HOME),
            extracted_from: None,
        }]
    );
}

#[test]
fn edit_config_opens_the_configuration_in_the_editor() {
    let mut harness = Harness::start_with_config(
        "/home/user",
        "/tmp",
        "[programs]\neditor = \"code -w {path}\"\n",
    );
    harness.take_effects();

    harness.press("Z");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Editor,
            program: "code".to_owned(),
            args: vec![OsString::from("-w"), OsString::from(CONFIG_PATH)],
            cwd: PathBuf::from(HOME),
            extracted_from: None,
        }]
    );
}

fn right_pane_without_a_place() -> Harness {
    let mut harness = Harness::start_unresolved(Os::Linux, "/home/user", "/tmp");
    harness.resolve(Side::Left, "/home/user", None);
    harness.load(Side::Left, vec![]);
    harness.press("Esc");
    harness.take_effects();
    harness
}

fn start_with_compare(compare: CompareState) -> Harness {
    let state = StateFile {
        compare,
        ..StateFile::default()
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/home/user"),
        Some("/tmp"),
        config_source(""),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/home/user", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    harness
}

fn modified(name: &str, ms: u64) -> Entry {
    let base = timestamp();
    Entry {
        modified: Some(Timestamp {
            at: base.at + Duration::from_millis(ms),
            ..base
        }),
        ..file(name)
    }
}

fn timestamp() -> Timestamp {
    Timestamp {
        at: std::time::SystemTime::UNIX_EPOCH,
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

// Starts without answering the request for the login shell's environment,
// with F2 bound to an external command.
fn start_with_term(os: Os, inherited: bool, config: &str) -> Harness {
    let config = format!(
        "[commands.term]\ncommand_line = \"term {{dir}}\"\n[keys.filelist]\n\"F2\" = \"$term\"\n{config}"
    );
    let Msg::Start(mut start) = start_msg_with(
        os,
        Some(HOME),
        Some("/tmp"),
        config_source(&config),
        Ok(None),
    ) else {
        unreachable!()
    };
    start.inherited = inherited;
    let mut harness = Harness::start_raw(Msg::Start(start));
    harness.resolve(Side::Left, HOME, None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![file("a")]);
    harness.load(Side::Right, vec![]);
    harness
}

fn last_read_base(harness: &mut Harness, side: Side) -> Option<PathBuf> {
    harness
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::ReadDir {
                side: read_side,
                location,
                ..
            } if read_side == side => Some(location.base),
            _ => None,
        })
        .next_back()
}

fn many_bookmarks() -> Harness {
    let mut harness = Harness::start("/home/user", "/tmp");
    let config = "[[bookmarks]]\nname = \"b\"\npath = \"/b\"\n".repeat(20);
    harness.config(&config);
    harness.send(Msg::PopupRows { rows: 5 });
    harness.press("J");
    harness.take_effects();
    harness
}

fn back_to_b_with_the_history_open() -> Harness {
    let state = StateFile {
        left: PaneState {
            history: vec![PathBuf::from("/a"), PathBuf::from("/b")],
            history_pos: None,
            ..PaneState::default()
        },
        ..StateFile::default()
    };
    let mut harness = Harness::start_from(start_msg_with(
        Os::Linux,
        Some("/c"),
        Some("/tmp"),
        config_source(SAVE_HISTORY),
        Ok(Some(state)),
    ));
    harness.resolve(Side::Left, "/c", None);
    harness.resolve(Side::Right, "/tmp", None);
    harness.load(Side::Left, vec![]);
    harness.load(Side::Right, vec![]);
    harness.press("Ctrl+Shift+Left");
    harness.load(Side::Left, vec![]);
    harness.press("H");
    assert_eq!(
        harness.popup_labels(),
        [shown_place("/c"), "/b *".to_owned(), "/a".to_owned()]
    );
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    harness.take_effects();
    harness
}

fn theme_light_loaded() -> Harness {
    let mut harness = Harness::start("/home/user", "/tmp");
    harness.config("[colors]\ntheme = \"light\"\n");
    harness
}

// Seven lines in the log, which shows six rows.
fn log_of_seven() -> Harness {
    let mut harness = Harness::start("/a/b/c/d/e/f/g/h", "/tmp");
    for _ in 0..6 {
        harness.press("Backspace");
        harness.fail_load(Side::Left, "boom");
    }
    harness
}

fn saved_history(places: &[&str]) -> StateFile {
    StateFile {
        left: PaneState {
            history: places.iter().map(PathBuf::from).collect(),
            ..PaneState::default()
        },
        ..StateFile::default()
    }
}
