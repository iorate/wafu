use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::app::{
    Change, ClipboardText, Effect, FreeSpace, IoEvent, MenuAnchor, MouseInput, Msg, Os, Side,
    SpawnName,
};
use crate::command::Command;
use crate::entry::{Entry, EntryKind, SpecialKind};
use crate::error::IoError;
use crate::external::{CommandLine, Expansion};
use crate::filter::Filter;
use crate::location::Location;
use crate::operation::{
    EntryFate, FindQuery, OperationEvent, OperationKind, OperationSpec, Outcome, Reply, Sources,
};
use crate::popup::Popup;
use crate::test_support::{
    APP_NAME, Harness, LEFT, RIGHT, dir, executable, file, path, shown, shown_place, special,
};
use crate::view::ItemKind;

const WIN_LEFT: &str = r"C:\Users\me";
const WIN_RIGHT: &str = r"D:\";

#[test]
fn copy_starts_an_operation_on_the_marked_entries_in_display_order() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("C");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Paths(vec![path(LEFT, "a"), path(LEFT, "c")]),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })]
    );
    assert_eq!(harness.marks(Side::Left), ["a", "c"]);
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Copying");
    assert!(popup.progress);
}

#[test]
fn move_without_marks_takes_the_cursor_entry() {
    let mut harness = three_files();
    cursor_only(&mut harness);
    harness.press("Down");
    harness.press("Down");
    harness.take_effects();

    harness.press("M");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Move,
            sources: Sources::Paths(vec![path(LEFT, "b")]),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Moving");
}

#[test]
fn destructive_commands_require_marks_by_default() {
    let mut harness = three_files();
    harness.press("Down");
    harness.take_effects();

    for (key, command) in [
        ("C", "copy"),
        ("M", "move"),
        ("D", "delete"),
        ("Shift+D", "trash"),
    ] {
        harness.press(key);
        assert_eq!(harness.take_effects(), vec![]);
        assert_eq!(harness.view().popup, None);
        assert_eq!(
            harness.log().last().map(String::as_str),
            Some(format!("Cannot run {command}: no marks").as_str())
        );
    }

    harness.press("Space");
    harness.press("C");
    assert!(harness.start_operation().is_some());
}

#[test]
fn copy_without_a_location_on_the_other_side_is_logged() {
    let mut harness = Harness::start_both_pending(Os::Linux, LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Esc");
    cursor_only(&mut harness);
    harness.press("Down");
    harness.take_effects();

    harness.press("C");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot run copy: the other pane has no location")
    );
}

#[test]
fn copy_on_the_parent_row_takes_the_directory_itself() {
    let mut harness = three_files();
    cursor_only(&mut harness);
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("C");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Paths(vec![PathBuf::from(LEFT)]),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })]
    );
}

#[test]
fn an_operation_blocks_everything_but_cancel_and_new_window() {
    let mut harness = copying();

    harness.press("Q");
    harness.press("Enter");
    harness.press("Down");
    harness.press("Shift+Esc");
    harness.click(Side::Left, 1);
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.cursor_name(Side::Left), "c");

    harness.press("Alt+Z");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::SpawnNewWindow { .. }]
    ));

    harness.press("Esc");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");

    harness.press("Esc");
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn progress_is_shown_in_the_popup() {
    let mut harness = copying();
    assert_eq!(
        harness.view().popup.unwrap().message.as_deref(),
        Some("0 done")
    );

    harness.operation(OperationEvent::Progress {
        current: path(LEFT, "b"),
        done: 2,
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Copying");
    assert_eq!(
        popup.message,
        Some(format!("2 done: {}", path(LEFT, "b").display()))
    );
    assert!(popup.progress);
}

#[test]
fn finished_items_lose_their_marks_and_skipped_ones_keep_them() {
    let mut harness = copying();

    harness.operation(OperationEvent::ItemDone { index: 0 });
    assert_eq!(harness.marks(Side::Left), ["c"]);

    harness.finish(Outcome::Completed);

    assert_eq!(harness.marks(Side::Left), ["c"]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Copied a from {} to {}",
            shown_place(LEFT),
            shown_place(RIGHT)
        ))
    );
    assert_eq!(harness.view().popup, None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [
            Effect::ReadDir {
                side: Side::Left,
                location: left,
                ..
            },
            Effect::ReadDir {
                side: Side::Right,
                location: right,
                ..
            },
        ] if left.base == *LEFT && right.base == *RIGHT
    ));
    harness.press("Q");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::SaveState(_), Effect::Quit]
    ));
}

#[test]
fn an_item_partly_done_keeps_its_mark_and_is_summed_up_with_what_was_skipped() {
    let mut harness = copying();

    harness.operation(OperationEvent::Entry {
        item: 0,
        path: Path::new("a").join("x"),
        dest: PathBuf::from(RIGHT),
        fate: EntryFate::Skipped,
    });
    harness.operation(OperationEvent::ItemPartly { index: 0 });
    harness.finish(Outcome::Completed);

    assert_eq!(harness.marks(Side::Left), ["a", "c"]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Copied a from {} to {} (1 skipped)",
            shown_place(LEFT),
            shown_place(RIGHT)
        ))
    );
}

#[test]
fn an_item_the_operation_stopped_in_keeps_its_mark_and_is_logged_as_partly_done() {
    let mut harness = copying();

    harness.operation(OperationEvent::ItemStopped { index: 0 });
    harness.finish(Outcome::Cancelled);

    assert_eq!(harness.marks(Side::Left), ["a", "c"]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Partly copied a from {} to {}",
            shown_place(LEFT),
            shown_place(RIGHT)
        ))
    );
}

#[test]
fn a_conflict_opens_the_choices_and_letters_answer_them() {
    let mut harness = copying();

    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "a"),
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "File exists");
    assert_eq!(popup.message, Some(path(RIGHT, "a").display().to_string()));
    assert_eq!(
        harness.popup_labels(),
        [
            "",
            "Overwrite",
            "Skip",
            "Rename",
            "Abort",
            "",
            "Apply to all"
        ]
    );
    assert_eq!(harness.popup_items()[0].kind, ItemKind::Separator);
    assert_eq!(harness.popup_items()[5].kind, ItemKind::Separator);
    assert_eq!(popup.cursor, Some(1));
    assert!(!popup.progress);

    harness.press("O");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Overwrite { all: false })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Copying");

    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "c"),
        dest: path(RIGHT, "c"),
    });
    harness.press("A");
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    harness.press("s");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Skip { all: true })]
    );
}

#[test]
fn a_conflict_is_answered_from_the_cursor_too() {
    let mut harness = conflicting();

    harness.press("Up");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(6));
    harness.press("Space");
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));
    harness.press("Enter");
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));
    assert_eq!(harness.take_effects(), vec![]);
    harness.press("Down");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    harness.press("Down");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Skip { all: true })]
    );
}

#[test]
fn a_conflict_is_answered_with_the_mouse() {
    let mut harness = conflicting();

    harness.popup_double_click(6);
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));
    harness.popup_double_click(2);

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Skip { all: true })]
    );
}

#[test]
fn input_popups_ignore_the_popup_mouse() {
    let mut renaming = three_files();
    renaming.press("Down");
    renaming.press("R");
    let mut renaming_in_a_conflict = conflicting();
    renaming_in_a_conflict.press("R");
    let mut asking_for_a_password = copying();
    asking_for_a_password.operation(OperationEvent::NeedPassword {
        archive: path(LEFT, "a.zip"),
        level: 0,
        retry: false,
    });

    for mut harness in [renaming, renaming_in_a_conflict, asking_for_a_password] {
        harness.take_effects();
        let view = harness.view();
        assert!(
            view.popup
                .as_ref()
                .is_some_and(|popup| !popup.fields.is_empty())
        );

        harness.popup_click(0);
        harness.popup_double_click(0);
        harness.popup_wheel(3);

        assert_eq!(harness.view(), view);
        assert_eq!(harness.take_effects(), vec![]);
    }
}

#[test]
fn abort_cancels_the_operation() {
    let mut harness = conflicting();

    harness.press("Esc");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");
}

#[test]
fn the_abort_row_cancels_the_operation() {
    let mut harness = conflicting();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    assert_eq!(harness.view().popup.unwrap().cursor, Some(4));

    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");
}

#[test]
fn rename_in_a_conflict_asks_for_a_name() {
    let mut harness = copying();
    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "a.tar.gz"),
    });
    harness.press("R");
    assert_eq!(harness.view().popup.unwrap().fields[0].select, Some((0, 5)));
    harness.press("Esc");
    harness.press("S");
    harness.take_effects();
    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "a"),
    });
    harness.press("A");

    harness.press("R");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Rename");
    assert_eq!(
        popup.fields.first().map(|field| field.text.as_str()),
        Some("a")
    );
    assert_eq!(popup.fields[0].select, None);

    harness.press("Esc");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "File exists");
    assert_eq!(harness.popup_items()[6].kind, ItemKind::Check(true));

    harness.press("R");
    harness.edit("a");
    harness.press("Enter");
    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("R");
    harness.edit("a (copy)");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Rename(OsString::from(
            "a (copy)"
        )))]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Copying");
}

#[test]
fn rename_in_a_conflict_to_the_same_name_composed_differently_goes_back() {
    let mut harness = copying();
    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "\u{304b}\u{3099}"),
    });
    harness.press("R");
    harness.edit("\u{304c}");

    harness.press("Enter");

    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn rename_in_a_conflict_to_a_path_goes_back_with_an_error() {
    let mut harness = conflicting();
    harness.press("R");
    harness.edit("../b");

    harness.press("Enter");

    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().unwrap(),
        &format!("Cannot rename a -> ../b in {RIGHT}: contains a separator")
    );
}

#[cfg(unix)]
#[test]
fn rename_in_a_conflict_left_unchanged_on_a_non_utf8_name_goes_back() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut harness = copying();
    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: PathBuf::from(RIGHT).join(OsStr::from_bytes(b"a\xff")),
    });
    harness.press("R");

    harness.press("Enter");

    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn closing_the_window_during_an_operation_asks_first() {
    let mut harness = conflicting();

    harness.send(Msg::CloseRequested);

    assert_eq!(harness.take_effects(), vec![]);
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Quit");
    assert_eq!(
        popup.message.as_deref(),
        Some("An operation is in progress")
    );
    assert_eq!(harness.popup_labels(), ["", "Quit", "Keep running"]);
    assert_eq!(harness.popup_items()[0].kind, ItemKind::Separator);
    assert_eq!(popup.cursor, Some(1));

    harness.press("N");
    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);

    harness.send(Msg::CloseRequested);
    harness.send(Msg::CloseRequested);
    harness.press("Esc");
    assert_eq!(harness.view().popup.unwrap().title, "File exists");

    harness.send(Msg::CloseRequested);
    harness.press("Down");
    harness.press("Enter");
    assert_eq!(harness.view().popup.unwrap().title, "File exists");

    harness.send(Msg::CloseRequested);
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");

    harness.finish(Outcome::Cancelled);
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Copy cancelled")
    );
    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::ReadDir { .. },
            Effect::ReadDir { .. },
            Effect::SaveState(_),
            Effect::Quit
        ]
    ));
}

#[test]
fn a_second_confirmed_quit_ends_a_cancellation_that_never_finishes() {
    let mut harness = copying();
    harness.send(Msg::CloseRequested);
    harness.press("Y");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");

    harness.send(Msg::CloseRequested);
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Quit");
    assert_eq!(
        popup.message.as_deref(),
        Some("The cancellation has not finished; partial files may be left behind")
    );
    harness.press("Y");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::SaveState(_), Effect::Quit]
    ));
}

#[test]
fn closing_the_window_while_renaming_in_a_conflict_puts_the_input_back_on_continue() {
    let mut harness = conflicting();
    harness.press("R");
    harness.edit("a (co");
    harness.take_effects();

    harness.send(Msg::CloseRequested);
    assert_eq!(harness.view().popup.unwrap().title, "Quit");
    harness.press("N");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Rename");
    assert_eq!(harness.popup_fields(), ["a (co"]);
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Rename(OsString::from(
            "a (co"
        )))]
    );
}

#[test]
fn a_conflict_during_the_quit_confirmation_waits_behind_it() {
    let mut harness = copying();
    harness.send(Msg::CloseRequested);

    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "a"),
    });

    assert_eq!(harness.view().popup.unwrap().title, "Quit");
    harness.press("N");
    assert_eq!(harness.view().popup.unwrap().title, "File exists");
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn delete_asks_once_and_names_a_single_target() {
    let mut harness = three_files();
    cursor_only(&mut harness);
    harness.press("Down");
    harness.take_effects();

    harness.press("D");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Delete");
    assert_eq!(popup.message, None);
    assert_eq!(names_to_delete(&harness), ["a"]);
    assert_eq!(harness.popup_labels(), ["", "Delete", "Cancel"]);
    assert_eq!(harness.popup_items()[0].kind, ItemKind::Separator);
    assert_eq!(popup.cursor, Some(1));
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("N");
    assert_eq!(harness.view().popup, None);
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("D");
    harness.press("Esc");
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("D");
    harness.press("Y");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Delete,
            sources: Sources::Paths(vec![path(LEFT, "a")]),
            dest: None,
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Deleting");
}

#[test]
fn alt_keys_scroll_the_names_to_delete_while_the_arrows_move_the_cursor() {
    let mut harness = confirming_delete(8);

    harness.press("Alt+Down");
    harness.press("Down");

    assert_eq!(
        names_to_delete(&harness),
        ["f01", "f02", "f03", "f04", "f05"]
    );
    assert_eq!(harness.view().popup.unwrap().cursor, Some(2));
}

#[test]
fn the_wheel_scrolls_the_names_to_delete() {
    let mut harness = confirming_delete(8);

    harness.popup_wheel(2);

    assert_eq!(names_to_delete(&harness)[0], "f02");
}

#[test]
fn the_scrollbar_scrolls_the_names_to_delete_up_to_the_end() {
    let mut harness = confirming_delete(8);

    harness.send(Msg::Mouse(MouseInput::PopupScrollTo { top: 100 }));

    assert_eq!(names_to_delete(&harness)[0], "f03");
}

#[test]
fn delete_counts_several_targets_and_enter_confirms() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("D");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Delete,
            sources: Sources::Paths(vec![path(LEFT, "a"), path(LEFT, "b")]),
            dest: None,
            output: None,
        })]
    );

    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.operation(OperationEvent::ItemDone { index: 1 });
    harness.finish(Outcome::Completed);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Deleted a, b from {}", shown_place(LEFT)))
    );
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
}

#[test]
fn delete_takes_the_directory_the_confirmation_was_opened_in() {
    let mut harness = three_files();
    cursor_only(&mut harness);
    harness.press("Down");
    harness.press("D");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.press("Y");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Delete,
            sources: Sources::Paths(vec![path(LEFT, "a")]),
            dest: None,
            output: None,
        })]
    );
}

#[test]
fn trash_starts_at_once() {
    let mut harness = three_files();
    cursor_only(&mut harness);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+D");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Trash,
            sources: Sources::Paths(vec![path(LEFT, "a")]),
            dest: None,
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Moving to trash");

    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Moved a from {} to the trash", shown_place(LEFT)))
    );
}

#[test]
fn calculate_size_starts_at_once_and_logs_the_total_without_reading_again() {
    let mut harness = three_files();
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+I");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::CalculateSize,
            sources: Sources::Paths(vec![path(LEFT, "a")]),
            dest: None,
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Calculating size");

    harness.finish(Outcome::Measured {
        files: 1,
        directories: 0,
        bytes: 1234,
    });
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Size of a in {}: 1,234 bytes (1.3KB) in 0 directories and 1 file",
            shown_place(LEFT)
        ))
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn calculate_size_logs_what_it_could_not_read_and_counts_it() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Shift+I");
    let unreadable = path(LEFT, "a").join("x");

    harness.operation(OperationEvent::Unreadable {
        path: unreadable.clone(),
        error: IoError::new("denied"),
    });
    harness.finish(Outcome::Measured {
        files: 0,
        directories: 1,
        bytes: 0,
    });

    let log = harness.log();
    assert_eq!(
        log[log.len() - 2..],
        [
            format!("Skipped {}: denied", unreadable.display()),
            format!(
                "Size of a in {}: 0 bytes in 1 directory and 0 files (1 skipped)",
                shown_place(LEFT)
            ),
        ]
    );
}

#[test]
fn calculate_size_on_disk_starts_at_once_and_logs_the_total_without_reading_again() {
    let mut harness = three_files();
    harness.press("Down");
    harness.take_effects();

    harness.press("I");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::CalculateSizeOnDisk,
            sources: Sources::Paths(vec![path(LEFT, "a")]),
            dest: None,
            output: None,
        })]
    );
    assert_eq!(
        harness.view().popup.unwrap().title,
        "Calculating size on disk"
    );

    harness.finish(Outcome::Measured {
        files: 1,
        directories: 0,
        bytes: 4096,
    });
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Size on disk of a in {}: 4,096 bytes (4.0KB) in 0 directories and 1 file",
            shown_place(LEFT)
        ))
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn find_asks_for_a_pattern_and_searches_the_pane_s_directory_as_the_pane_shows_it() {
    let mut harness = three_files();
    harness.press(".");
    harness.take_effects();

    harness.press("Shift+F");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Find");
    assert_eq!(popup.fields[0].text, "");
    harness.edit("*.rs");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::StartOperation(OperationSpec {
            kind: OperationKind::Find,
            sources: Sources::Find(FindQuery {
                dir: PathBuf::from(LEFT),
                pattern: Filter::parse("*.rs").unwrap().unwrap(),
                show_hidden: true,
                max_matches: 10_000,
            }),
            dest: None,
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Finding");
}

#[test]
fn find_uses_the_configured_max_find_matches() {
    let mut harness = three_files();
    harness.config("[filelist]\nmax_find_matches = 5\n");
    harness.take_effects();

    harness.press("Shift+F");
    harness.edit("*");
    harness.press("Enter");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::StartOperation(OperationSpec {
            sources: Sources::Find(FindQuery { max_matches: 5, .. }),
            ..
        })]
    ));
}

#[test]
fn find_with_empty_text_does_nothing() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Shift+F");
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn find_lists_the_paths_found() {
    let mut harness = three_files();
    harness.press("Shift+F");
    harness.edit("*.rs");
    harness.press("Enter");
    harness.take_effects();

    harness.finish(Outcome::Found {
        paths: vec![path(LEFT, "a").join("b.rs"), path(LEFT, "c.rs")],
        truncated: false,
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Find");
    assert_eq!(
        harness.popup_labels(),
        [
            Path::new("a").join("b.rs").display().to_string(),
            "c.rs".to_owned()
        ]
    );
    assert_eq!(harness.log(), Vec::<String>::new());
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn find_goes_to_the_path_picked() {
    let mut harness = three_files();
    harness.press("Shift+F");
    harness.edit("*.rs");
    harness.press("Enter");
    harness.finish(Outcome::Found {
        paths: vec![
            PathBuf::from("/home/user/a/b.rs"),
            PathBuf::from("/home/user/c.rs"),
        ],
        truncated: false,
    });
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::new(PathBuf::from("/home/user/a"))
    ));
    harness.load(Side::Left, vec![file("a.rs"), file("b.rs")]);
    assert_eq!(harness.cursor_name(Side::Left), "b.rs");
}

#[test]
fn find_with_no_matches_shows_an_empty_list_that_says_so() {
    let mut harness = three_files();
    harness.press("Shift+F");
    harness.edit("*.rs");
    harness.press("Enter");

    harness.finish(Outcome::Found {
        paths: Vec::new(),
        truncated: false,
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.note, Some("No matches".to_owned()));
    assert_eq!(popup.items, None);
}

#[test]
fn find_stopped_at_the_limit_logs_it_and_lists_what_it_found() {
    let mut harness = three_files();
    harness.press("Shift+F");
    harness.edit("*");
    harness.press("Enter");

    harness.finish(Outcome::Found {
        paths: vec![PathBuf::from("/home/user/a"), PathBuf::from("/home/user/b")],
        truncated: true,
    });

    assert_eq!(
        harness.log(),
        [format!(
            "Find stopped at 2 matches for \"*\" in {}",
            shown_place(LEFT)
        )]
    );
    assert_eq!(harness.popup_labels(), ["a", "b"]);
}

#[test]
fn rename_opens_with_the_name_and_selects_everything_but_the_extension() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a.tar.gz"), dir("conf.d")]);
    harness.press("Down");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "conf.d");

    harness.press("R");
    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Rename");
    assert_eq!(
        popup.fields.first().map(|field| field.text.as_str()),
        Some("conf.d")
    );
    assert_eq!(popup.fields[0].select, None);
    harness.press("Esc");

    harness.press("Down");
    harness.press("R");
    let popup = harness.view().popup.unwrap();
    assert_eq!(
        popup.fields.first().map(|field| field.text.as_str()),
        Some("a.tar.gz")
    );
    assert_eq!(popup.fields[0].select, Some((0, 5)));
}

#[test]
fn rename_opens_with_unprintable_characters_in_the_name_left_as_they_are() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("Icon\r")]);
    harness.press("Down");

    harness.press("R");

    assert_eq!(harness.popup_fields(), ["Icon\r"]);
}

#[test]
fn rename_to_the_same_name_composed_differently_does_nothing() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("\u{304b}\u{3099}")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("R");
    harness.edit("\u{304c}");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn rename_to_a_path_is_an_error() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("R");
    harness.edit("b/c");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().unwrap(),
        &format!(
            "Cannot rename a -> b/c in {}: contains a separator",
            shown_place(LEFT)
        )
    );
}

#[test]
fn rename_on_windows_refuses_a_name_with_a_drive_prefix() {
    let mut harness = windows_files();
    harness.press("Down");
    harness.take_effects();

    harness.press("R");
    harness.edit("c:b");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn rename_takes_the_directory_the_popup_was_opened_in() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("R");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("z");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Rename {
            from: path(LEFT, "a"),
            to: path(LEFT, "z"),
        }]
    );
}

#[cfg(unix)]
#[test]
fn rename_left_unchanged_on_a_non_utf8_name_only_closes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    use crate::entry::Entry;

    let name = OsStr::from_bytes(b"a\xff");
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(
        Side::Left,
        vec![Entry {
            name: name.to_owned(),
            ..file("")
        }],
    );
    harness.press("Down");
    harness.take_effects();
    harness.press("R");

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().popup, None);

    harness.press("R");
    harness.edit("b");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Rename {
            from: PathBuf::from(LEFT).join(name),
            to: path(LEFT, "b"),
        }]
    );
}

#[test]
fn rename_takes_the_cursor_entry_whatever_is_marked() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "c");

    harness.press("R");

    assert_eq!(harness.popup_fields(), ["c"]);
}

#[test]
fn rename_on_the_parent_row_renames_the_directory_itself_and_follows_it() {
    let mut harness = three_files();
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("R");
    assert_eq!(harness.popup_fields(), ["user"]);
    harness.edit("me");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Rename {
            from: PathBuf::from(LEFT),
            to: PathBuf::from("/home/me"),
        }]
    );

    harness.changed_result(
        Change::Renamed {
            from: PathBuf::from(LEFT),
            to: PathBuf::from("/home/me"),
        },
        None,
    );
    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::Watch {
                side: Side::Left,
                path
            },
            Effect::ReadDir {
                side: Side::Left,
                location,
                ..
            }
        ] if path == Path::new("/home/me")
            && *location == Location::new(PathBuf::from("/home/me"))
    ));
    harness.load(Side::Left, vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home/me"));
}

#[test]
fn a_rename_puts_the_cursor_on_the_new_name() {
    let mut harness = three_files();
    harness.press("Down");
    harness.take_effects();

    harness.changed_result(
        Change::Renamed {
            from: path(LEFT, "a"),
            to: path(LEFT, "z"),
        },
        None,
    );

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
    harness.load(Side::Left, vec![file("b"), file("c"), file("z")]);
    assert_eq!(harness.cursor_name(Side::Left), "z");
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Renamed a -> z in {LEFT}"))
    );
}

#[test]
fn a_failed_rename_only_logs() {
    let mut harness = three_files();
    harness.take_effects();

    harness.changed_result(
        Change::Renamed {
            from: path(LEFT, "z"),
            to: path(LEFT, "a"),
        },
        Some("busy"),
    );

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Cannot rename z -> a in {LEFT}: busy"))
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn a_rename_into_another_directory_reloads_both_directories() {
    let mut harness = three_files();
    harness.take_effects();

    harness.changed_result(
        Change::Renamed {
            from: path(LEFT, "a"),
            to: path(RIGHT, "a"),
        },
        None,
    );

    assert!(matches!(
        harness.take_effects().as_slice(),
        [
            Effect::ReadDir {
                side: Side::Right,
                ..
            },
            Effect::ReadDir {
                side: Side::Left,
                ..
            }
        ]
    ));
}

#[test]
fn a_change_reloads_every_pane_showing_the_directory() {
    let mut harness = Harness::start(LEFT, LEFT);
    harness.take_effects();

    harness.changed_result(Change::FileCreated(path(LEFT, "n")), None);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [
            Effect::ReadDir {
                side: Side::Left,
                ..
            },
            Effect::ReadDir {
                side: Side::Right,
                ..
            }
        ]
    ));
    harness.load(Side::Left, vec![file("n")]);
    harness.load(Side::Right, vec![file("n")]);
    assert_eq!(harness.cursor_name(Side::Left), "n");
    assert_eq!(harness.cursor_name(Side::Right), "..");
}

#[test]
fn new_dir_creates_nested_directories_and_goes_to_the_new_one() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("K");
    assert_eq!(harness.view().popup.unwrap().title, "New directory");
    harness.edit("a/b/c");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Mkdir(PathBuf::from(LEFT).join("a/b/c"))]
    );

    harness.changed_result(Change::DirCreated(PathBuf::from(LEFT).join("a/b/c")), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { side: Side::Left, location, .. }]
            if location.base == PathBuf::from(LEFT).join("a/b/c")
    ));
}

#[test]
fn new_dir_refuses_a_path_that_leads_out_of_the_directory() {
    for name in ["/etc/x", "a/../../x"] {
        let mut harness = Harness::start(LEFT, RIGHT);
        harness.take_effects();
        harness.press("K");
        harness.edit(name);
        harness.press("Enter");

        assert_eq!(harness.take_effects(), vec![], "{name}");
        assert_eq!(
            harness.log().last().cloned(),
            Some(format!(
                "Cannot create directory {name} in {}: invalid name",
                shown_place(LEFT)
            )),
            "{name}"
        );
    }
}

#[test]
fn new_dir_skips_empty_and_dot_parts_of_the_path() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("K");
    harness.edit("./a//b/");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Mkdir(PathBuf::from(LEFT).join("a").join("b"))]
    );
}

#[test]
fn new_dir_on_windows_splits_the_path_at_backslashes_too() {
    let mut harness = windows_files();

    harness.press("K");
    harness.edit(r"a\b");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Mkdir(path(WIN_LEFT, "a").join("b"))]
    );
}

#[test]
fn new_dir_goes_to_the_folded_place_of_what_was_made() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.take_effects();

    harness.changed_result(Change::DirCreated(PathBuf::from(LEFT).join("../x")), None);

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { side: Side::Left, location, .. }]
            if location.base == Path::new("/home/x")
    ));
}

#[test]
fn new_dir_without_going_to_it_puts_the_cursor_on_the_first_component() {
    let mut harness =
        Harness::start_with_config(LEFT, RIGHT, "[filelist]\nnew_dir_goes_to_dir = false\n");
    harness.load(Side::Left, vec![file("x")]);
    harness.take_effects();

    harness.changed_result(Change::DirCreated(PathBuf::from(LEFT).join("a/b")), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            ..
        }]
    ));
    harness.load(Side::Left, vec![dir("a"), file("x")]);
    assert_eq!(harness.cursor_name(Side::Left), "a");
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Created directory {} in {}",
            Path::new("a").join("b").display(),
            shown_place(LEFT)
        ))
    );
}

#[test]
fn new_dir_makes_the_directory_in_the_place_the_popup_was_opened_in() {
    let mut harness = three_files();
    harness.press("K");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("x");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![Effect::Mkdir(path(LEFT, "x"))]);
}

#[test]
fn a_failed_new_dir_is_logged() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("x")]);
    harness.take_effects();

    harness.changed_result(Change::DirCreated(path(LEFT, "x")), Some("already exists"));

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot create directory x in {}: already exists",
            shown_place(LEFT)
        ))
    );
}

#[test]
fn new_file_creates_an_empty_file_and_puts_the_cursor_on_it() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("?");
    harness.edit("new_file");
    harness.press("Enter");
    assert_eq!(harness.view().popup.unwrap().title, "New file");
    harness.edit("n.txt");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::CreateFile(path(LEFT, "n.txt"))]
    );

    harness.changed_result(Change::FileCreated(path(LEFT, "n.txt")), None);
    harness.take_effects();
    harness.load(Side::Left, vec![file("a"), file("n.txt")]);
    assert_eq!(harness.cursor_name(Side::Left), "n.txt");
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Created n.txt in {}", shown_place(LEFT)))
    );
}

#[test]
fn new_file_refuses_a_name_that_is_a_path() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Shift+K");
    harness.edit("sub/n.txt");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot create sub/n.txt in {}: contains a separator",
            shown_place(LEFT)
        ))
    );
}

#[test]
fn a_creation_in_the_other_pane_logs_its_name_in_that_pane_s_directory() {
    let mut harness = three_files();

    harness.changed_result(Change::FileCreated(path(RIGHT, "n.txt")), None);

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!("Created n.txt in {}", shown_place(RIGHT)))
    );
}

#[test]
fn a_creation_outside_both_panes_logs_its_name_in_its_parent() {
    let mut harness = three_files();

    harness.changed_result(Change::FileCreated(path("/elsewhere", "n.txt")), None);

    assert_eq!(
        harness.log().last().cloned(),
        Some("Created n.txt in /elsewhere".to_owned())
    );
}

#[test]
fn new_file_creates_the_file_in_the_place_the_popup_was_opened_in() {
    let mut harness = three_files();
    harness.press("?");
    harness.edit("new_file");
    harness.press("Enter");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("n.txt");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::CreateFile(path(LEFT, "n.txt"))]
    );
}

#[test]
fn new_text_refuses_a_name_that_is_a_path() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Shift+E");
    harness.edit("../notes.txt");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn new_text_names_and_opens_the_file_in_the_place_the_popup_was_opened_in() {
    let mut harness =
        Harness::start_with_config(LEFT, RIGHT, "[programs]\neditor = \"ed {path}\"\n");
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.press("Shift+E");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("notes.txt");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::CreateFile(path(LEFT, "notes.txt"))]
    );

    harness.changed_result(Change::FileCreated(path(LEFT, "notes.txt")), None);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Editor,
            program: "ed".to_owned(),
            args: vec![path(LEFT, "notes.txt").into_os_string()],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn new_text_without_creating_opens_the_editor_in_the_place_the_popup_was_opened_in() {
    let mut harness = Harness::start_with_config(
        LEFT,
        RIGHT,
        "[filelist]\nnew_text_creates_file = false\n[programs]\neditor = \"ed {path}\"\n",
    );
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.press("Shift+E");
    harness.vanish(Side::Left, "/home", vec![file("a")]);
    assert_eq!(harness.view().left.path, shown_place("/home"));

    harness.edit("notes.txt");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Editor,
            program: "ed".to_owned(),
            args: vec![OsString::from(shown(LEFT, "notes.txt"))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn new_text_creates_the_file_and_then_opens_it_in_the_editor() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Shift+E");
    assert_eq!(harness.view().popup.unwrap().title, "New text");
    harness.edit("notes.txt");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::CreateFile(path(LEFT, "notes.txt"))]
    );

    harness.changed_result(Change::FileCreated(path(LEFT, "notes.txt")), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [
            Effect::Spawn { program, args, .. },
            Effect::ReadDir { side: Side::Left, .. }
        ] if program == "xdg-open" && *args == [path(LEFT, "notes.txt").into_os_string()]
    ));

    // A file made some other way is not opened.
    harness.load(Side::Left, vec![]);
    harness.changed_result(Change::FileCreated(path(LEFT, "other.txt")), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir { .. }]
    ));
}

#[test]
fn new_text_on_an_existing_name_only_logs() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Shift+E");
    harness.edit("a");
    harness.press("Enter");
    harness.take_effects();
    harness.changed_result(Change::FileCreated(path(LEFT, "a")), Some("already exists"));

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot create a in {}: already exists",
            shown_place(LEFT)
        ))
    );
    harness.changed_result(Change::FileCreated(path(LEFT, "a")), None);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir { .. }]
    ));
}

#[test]
fn edit_opens_the_cursor_entry_whatever_is_marked() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("E");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Editor,
            program: "xdg-open".to_owned(),
            args: vec![OsString::from(shown(LEFT, "c"))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn edit_does_nothing_on_a_directory() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![dir("d")]);
    harness.take_effects();

    harness.press("E");
    harness.press("Down");
    harness.press("E");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn edit_refuses_a_special_file() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![special("fifo", SpecialKind::Fifo)]);
    harness.press("Down");
    harness.take_effects();

    harness.press("E");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot edit {}: not a regular file",
            shown(LEFT, "fifo")
        )]
    );
}

#[test]
fn open_alternative_starts_the_rule_for_the_extension_on_the_cursor_entry_alone() {
    let mut harness = Harness::start_with_config(
        LEFT,
        RIGHT,
        "[open_alternative.extensions]\npdf = \"view {path}\"\n",
    );
    harness.load(Side::Left, vec![file("a.pdf"), file("b.PDF")]);
    harness.press("Down");
    harness.press("Space");
    assert_eq!(harness.cursor_name(Side::Left), "b.PDF");
    harness.take_effects();

    harness.press("Shift+Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::OpenAlternative),
            program: "view".to_owned(),
            args: vec![OsString::from(shown(LEFT, "b.PDF"))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn open_alternative_starts_the_dir_rule_on_a_directory() {
    let mut harness =
        Harness::start_with_config(LEFT, RIGHT, "[open_alternative]\ndir = \"code {path}\"\n");
    harness.load(Side::Left, vec![dir("d")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::OpenAlternative),
            program: "code".to_owned(),
            args: vec![OsString::from(shown(LEFT, "d"))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn open_alternative_on_the_parent_row_starts_the_dir_rule_on_the_directory_itself() {
    let mut harness =
        Harness::start_with_config(LEFT, RIGHT, "[open_alternative]\ndir = \"code {path}\"\n");
    harness.load(Side::Left, vec![dir("d")]);
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("Shift+Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::OpenAlternative),
            program: "code".to_owned(),
            args: vec![OsString::from(shown_place(LEFT))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn open_alternative_rules_win_over_entering_an_archive_and_running_a_program() {
    let mut harness = Harness::start_with_config(
        LEFT,
        RIGHT,
        "[open_alternative.extensions]\nzip = \"z {path}\"\nsh = \"s {path}\"\n",
    );
    harness.load(Side::Left, vec![file("a.zip"), executable("run.sh")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+Enter");
    harness.press("Down");
    harness.press("Shift+Enter");

    let started: Vec<(String, Vec<OsString>)> = harness
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Spawn { program, args, .. } => Some((program, args)),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        [
            ("z".to_owned(), vec![OsString::from(shown(LEFT, "a.zip"))]),
            ("s".to_owned(), vec![OsString::from(shown(LEFT, "run.sh"))]),
        ]
    );
    assert!(harness.popup().is_none());
    assert_eq!(harness.view().left.path, shown_place(LEFT));
}

#[test]
fn open_alternative_without_a_rule_does_what_open_does() {
    let broken = Entry {
        kind: EntryKind::Symlink { target: None },
        ..file("broken.txt")
    };
    let cases = [
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            dir("d"),
            0,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            dir("d"),
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            file("a.md"),
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            file("txt"),
            1,
        ),
        (
            "[open_alternative]\ndir = \"alt {path}\"\n",
            file("a.txt"),
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            broken,
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            special("p.txt", SpecialKind::Fifo),
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            file("a.zip"),
            1,
        ),
        (
            "[open_alternative.extensions]\ntxt = \"alt {path}\"\n",
            executable("run"),
            1,
        ),
    ];

    for (config, entry, downs) in cases {
        let name = entry.name.to_string_lossy().into_owned();
        let run = |key: &str| {
            let mut harness = Harness::start_with_config(LEFT, RIGHT, config);
            harness.load(Side::Left, vec![entry.clone()]);
            for _ in 0..downs {
                harness.press("Down");
            }
            harness.take_effects();
            harness.press(key);
            (harness.take_effects(), harness.view())
        };

        let (effects, view) = run("Shift+Enter");

        assert_eq!((effects, view), run("Enter"), "{name} after {downs} downs");
    }
}

#[test]
fn open_with_os_opens_the_cursor_entry_only() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.take_effects();

    harness.press("Ctrl+Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OpenWithOs(path(LEFT, "c"))]
    );
    assert_eq!(harness.cursor_name(Side::Left), "c");

    harness.send(Msg::Io(IoEvent::Opened {
        path: path(LEFT, "c"),
        error: Some(IoError::new("no application")),
    }));
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot open {}: no application",
            path(LEFT, "c").display()
        ))
    );
}

#[test]
fn open_with_os_on_the_parent_row_opens_the_directory_itself() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Home");
    harness.take_effects();

    harness.press("Ctrl+Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OpenWithOs(PathBuf::from(LEFT))]
    );
    assert_eq!(harness.cursor_name(Side::Left), "..");
}

#[test]
fn run_on_an_executable_puts_the_caret_after_its_quoted_path() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![executable("my tool")]);
    harness.press("Down");

    harness.press("X");

    let field = &harness.view().popup.unwrap().fields[0];
    let line = CommandLine::parse(&format!("{}a", field.text), Os::Linux).unwrap();
    assert_eq!(
        line.expand(&Expansion::default()).unwrap(),
        ["a"].map(OsString::from)
    );
    assert_eq!(field.select, Some((field.text.len(), field.text.len())));
}

#[test]
fn run_starts_the_cursor_item_in_the_pane_directory() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![executable("my tool")]);
    harness.press("Down");
    harness.press("X");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::Run),
            program: shown(LEFT, "my tool"),
            args: Vec::new(),
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn run_quotes_the_path_by_the_rules_of_windows_there() {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    harness.load(Side::Left, vec![executable("my tool.exe")]);
    harness.press("Down");

    harness.press("X");

    let text = &harness.popup_fields()[0];
    let line = CommandLine::parse(text, Os::Windows).unwrap();
    assert_eq!(
        line.program(),
        path(WIN_LEFT, "my tool.exe").to_string_lossy()
    );
}

#[test]
fn run_on_anything_else_puts_the_caret_before_its_quoted_path() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![dir("my dir")]);
    harness.press("Down");

    harness.press("X");

    let field = &harness.view().popup.unwrap().fields[0];
    let line = CommandLine::parse(&format!("p{}", field.text), Os::Linux).unwrap();
    assert_eq!(
        line.expand(&Expansion::default()).unwrap(),
        [OsString::from(shown(LEFT, "my dir"))]
    );
    assert_eq!(field.select, Some((0, 0)));
}

#[test]
fn run_doubles_the_braces_of_the_path() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("{dir}")]);
    harness.press("Down");

    harness.press("X");

    let text = &harness.popup_fields()[0];
    let line = CommandLine::parse(&format!("p{text}"), Os::Linux).unwrap();
    assert_eq!(
        line.expand(&Expansion::default()).unwrap(),
        [OsString::from(shown(LEFT, "{dir}"))]
    );
}

#[test]
fn run_command_line_starts_the_line_with_its_placeholders_filled_in_the_pane_directory() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("Shift+X");
    assert_eq!(harness.popup_fields(), [""]);
    harness.edit("tool {paths}");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::RunCommandLine),
            program: "tool".to_owned(),
            args: vec![OsString::from(shown(LEFT, "a"))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
    assert!(harness.popup().is_none());
}

#[test]
fn a_blank_command_line_closes_the_dialog_and_starts_nothing() {
    let mut harness = three_files();
    harness.press("Shift+X");
    harness.edit(" \t ");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.popup().is_none());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn a_command_line_without_a_program_is_logged() {
    let mut harness = three_files();
    harness.press("Shift+X");
    harness.edit("'' a");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot start run_command_line: '' a: no program given"]
    );
}

#[test]
fn open_with_os_in_an_empty_root_does_nothing() {
    let mut harness = Harness::start("/", RIGHT);
    harness.load(Side::Left, vec![]);
    harness.take_effects();

    harness.press("Ctrl+Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn log_copy_copies_every_kept_line_and_nothing_when_empty() {
    let mut harness = three_files();
    harness.press("?");
    harness.edit("log_clear");
    harness.press("Enter");
    harness.take_effects();

    harness.press("?");
    harness.edit("log_copy");
    harness.press("Enter");
    assert_eq!(harness.take_effects(), vec![]);

    for name in ["one", "two"] {
        harness.send(Msg::Io(IoEvent::ClipboardSet {
            about: ClipboardText::Log,
            error: Some(IoError::new(name)),
        }));
    }
    harness.press("?");
    harness.edit("log_copy");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Clipboard {
            text: "Cannot copy the log to the clipboard: one\n\
                   Cannot copy the log to the clipboard: two"
                .to_owned(),
            about: ClipboardText::Log,
        }]
    );
    echo_clipboard(
        &mut harness,
        Effect::Clipboard {
            text: String::new(),
            about: ClipboardText::Log,
        },
    );
    assert_eq!(
        harness.log().last().unwrap(),
        "Copied the log to the clipboard"
    );
}

#[test]
fn copy_path_on_the_parent_row_copies_the_directory_itself() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("?");
    harness.edit("copy_path");
    harness.press("Enter");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Clipboard { text, .. }] if *text == shown("/home", "user")
    ));
}

#[test]
fn copy_path_uses_slashes_on_windows_when_configured() {
    let mut harness = windows_with(file("a"));

    harness.press("Shift+Y");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Clipboard { text, .. }] if *text == shown(WIN_LEFT, "a")
    ));

    harness.config("[filelist]\ncopy_path_uses_slashes = true\n");
    harness.take_effects();
    harness.press("Shift+Y");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Clipboard { text, .. }] if text == "C:/Users/me/a"
    ));
}

#[test]
fn copy_path_keeps_backslashes_off_windows() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a\\b")]);
    harness.press("Down");
    harness.config("[filelist]\ncopy_path_uses_slashes = true\n");
    harness.take_effects();

    harness.press("Shift+Y");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Clipboard { text, .. }] if *text == shown(LEFT, "a\\b")
    ));
}

#[test]
fn shell_menu_is_windows_only() {
    let mut harness = three_files();
    harness.config("[keys.filelist]\n\"\\\\\" = \"shell_menu\"\n");
    harness.press("\\");
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot run shell_menu: available only on Windows")
    );

    let mut windows = Harness::start_on(Os::Windows, "C:\\", "D:\\");
    windows.press("\\");
    assert_eq!(windows.log(), Vec::<String>::new());
}

#[test]
fn shell_menu_from_the_keyboard_takes_the_marks_or_the_cursor_entry() {
    let mut harness = windows_files();
    harness.press("Down");
    harness.press("\\");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ShellMenu {
            paths: vec![path(WIN_LEFT, "a")],
            anchor: MenuAnchor::Row {
                side: Side::Left,
                row: 1,
            },
        }]
    );

    harness.press("Space");
    harness.press("Space");
    harness.take_effects();
    harness.press("\\");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ShellMenu {
            paths: vec![path(WIN_LEFT, "a"), path(WIN_LEFT, "b")],
            anchor: MenuAnchor::Row {
                side: Side::Left,
                row: 3,
            },
        }]
    );
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn shell_menu_on_the_parent_row_takes_the_directory_itself() {
    let mut harness = windows_files();
    harness.take_effects();

    harness.press("\\");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::ShellMenu {
            paths: vec![PathBuf::from(WIN_LEFT)],
            anchor: MenuAnchor::Row {
                side: Side::Left,
                row: 0,
            },
        }]
    );
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn shell_menu_in_an_empty_root_does_nothing() {
    let mut harness = Harness::start_on(Os::Windows, "/", WIN_RIGHT);
    harness.load(Side::Left, vec![]);
    harness.take_effects();

    harness.press("\\");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn right_click_on_windows_puts_the_cursor_on_the_row_and_opens_the_menu_at_the_pointer() {
    let mut harness = windows_files();
    harness.press("Tab");
    harness.take_effects();

    harness.right_click(Side::Left, 2);

    assert!(harness.view().left.active);
    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert_eq!(harness.view().title, format!("{WIN_LEFT} - {APP_NAME}"));
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ShellMenu {
            paths: vec![path(WIN_LEFT, "b")],
            anchor: MenuAnchor::Pointer,
        }]
    );
}

#[test]
fn right_click_takes_the_marks_like_the_key() {
    let mut harness = windows_files();
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.right_click(Side::Left, 2);

    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::ShellMenu {
            paths: vec![path(WIN_LEFT, "a")],
            anchor: MenuAnchor::Pointer,
        }]
    );
}

#[test]
fn right_click_past_the_rows_only_activates_the_pane() {
    let mut harness = windows_files();
    harness.press("Tab");
    harness.take_effects();

    harness.right_click(Side::Left, 7);

    assert!(harness.view().left.active);
    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert_eq!(harness.view().title, format!("{WIN_LEFT} - {APP_NAME}"));
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn a_failed_shell_menu_is_logged_and_a_closed_one_is_not() {
    let mut harness = windows_files();

    harness.send(Msg::Io(IoEvent::ShellMenuClosed { error: None }));
    assert_eq!(harness.log(), Vec::<String>::new());

    harness.send(Msg::Io(IoEvent::ShellMenuClosed {
        error: Some(IoError::new("no handler")),
    }));
    assert_eq!(harness.log(), ["Cannot show the shell menu: no handler"]);
}

#[test]
fn clipboard_copies_are_logged_with_what_was_copied_and_where_it_is() {
    let mut harness = three_files();
    harness.config("[keys.filelist]\n\"F2\" = \"copy_name\"\n\"F3\" = \"copy_path\"");
    harness.press("Down");
    harness.take_effects();
    let place = shown_place(LEFT);

    for (key, line) in [
        (
            "F2",
            format!("Copied the name of a in {place} to the clipboard"),
        ),
        (
            "F3",
            format!("Copied the path of a in {place} to the clipboard"),
        ),
    ] {
        harness.press(key);
        let effects = harness.take_effects();
        assert!(
            matches!(effects.as_slice(), [Effect::Clipboard { text, .. }] if text.ends_with('a')),
            "{effects:?}"
        );
        echo_clipboard(&mut harness, effects.into_iter().next().unwrap());
        assert_eq!(harness.log().last().unwrap(), &line);
    }

    harness.press("Space");
    harness.press("Space");
    for (key, line) in [
        (
            "F2",
            format!("Copied the names of a, b in {place} to the clipboard"),
        ),
        (
            "F3",
            format!("Copied the paths of a, b in {place} to the clipboard"),
        ),
    ] {
        harness.press(key);
        let effect = harness.take_effects().into_iter().next().unwrap();
        echo_clipboard(&mut harness, effect);
        assert_eq!(harness.log().last().unwrap(), &line);
    }

    harness.send(Msg::Io(IoEvent::ClipboardSet {
        about: ClipboardText::Log,
        error: Some(IoError::new("no clipboard")),
    }));
    assert_eq!(
        harness.log().last().unwrap(),
        "Cannot copy the log to the clipboard: no clipboard"
    );
}

#[test]
fn copy_files_takes_the_cursor_entry_without_marks_and_logs_its_name() {
    let mut harness = three_files();
    harness.press("Down");
    harness.take_effects();

    harness.press("Alt+C");

    assert_eq!(
        harness.take_effects(),
        [Effect::ClipboardFiles(vec![path(LEFT, "a")])]
    );
    harness.send(Msg::Io(IoEvent::ClipboardFilesSet {
        paths: vec![path(LEFT, "a")],
        error: None,
    }));
    assert_eq!(
        harness.log(),
        [format!("Copied a from {LEFT} to the clipboard")]
    );
}

#[test]
fn copy_files_takes_the_marks_and_keeps_them() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("Alt+C");

    let paths = vec![path(LEFT, "a"), path(LEFT, "c")];
    assert_eq!(
        harness.take_effects(),
        [Effect::ClipboardFiles(paths.clone())]
    );
    harness.send(Msg::Io(IoEvent::ClipboardFilesSet { paths, error: None }));
    assert_eq!(
        harness.log(),
        [format!("Copied a, c from {LEFT} to the clipboard")]
    );
    assert_eq!(harness.marks(Side::Left), ["a", "c"]);
}

#[test]
fn a_failed_copy_files_is_logged() {
    let mut harness = three_files();

    harness.send(Msg::Io(IoEvent::ClipboardFilesSet {
        paths: vec![path(LEFT, "a")],
        error: Some(IoError::new("no clipboard")),
    }));

    assert_eq!(
        harness.log(),
        [format!(
            "Cannot copy a from {LEFT} to the clipboard: no clipboard"
        )]
    );
}

#[test]
fn drag_on_windows_activates_the_pane_and_drags_the_row_pressed_on() {
    let mut harness = windows_files();
    harness.press("Tab");
    harness.take_effects();

    harness.drag(Side::Left, 2);

    assert!(harness.view().left.active);
    assert_eq!(harness.cursor_name(Side::Left), "b");
    assert_eq!(
        harness.take_effects(),
        [Effect::DragFiles(vec![path(WIN_LEFT, "b")])]
    );
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn drag_takes_the_marks_without_the_row_pressed_on_and_keeps_them() {
    let mut harness = windows_files();
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.drag(Side::Left, 3);

    assert_eq!(harness.cursor_name(Side::Left), "c");
    assert_eq!(
        harness.take_effects(),
        [Effect::DragFiles(vec![path(WIN_LEFT, "a")])]
    );
    assert_eq!(harness.marks(Side::Left), ["a"]);
}

#[test]
fn drag_past_the_rows_does_nothing() {
    let mut harness = windows_files();
    harness.press("Tab");
    harness.take_effects();

    harness.drag(Side::Left, 7);

    assert!(!harness.view().left.active);
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn drag_on_macos_drags_the_row_pressed_on() {
    let mut harness = Harness::start_on(Os::MacOs, LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a"), file("b")]);
    harness.take_effects();

    harness.drag(Side::Left, 2);

    assert_eq!(
        harness.take_effects(),
        [Effect::DragFiles(vec![path(LEFT, "b")])]
    );
}

#[test]
fn drag_on_linux_does_nothing_and_says_nothing() {
    let mut harness = three_files();
    harness.take_effects();

    harness.drag(Side::Left, 2);

    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn drag_refuses_a_link_among_the_marks() {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    let link = Entry {
        kind: EntryKind::Symlink { target: None },
        ..file("b")
    };
    harness.load(Side::Left, vec![file("a"), link]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.drag(Side::Left, 1);

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot drag: b in {WIN_LEFT} is a link, which cannot be dragged to another application"
        )]
    );
}

#[test]
fn drag_on_windows_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));

    harness.drag(Side::Left, 1);

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot drag: notes. in {WIN_LEFT} has a name that ends with a dot or a space, \
             which Windows does not allow"
        )]
    );
}

#[test]
fn a_failed_drag_is_logged_with_its_target_and_a_finished_one_is_not() {
    let mut harness = windows_files();

    harness.send(Msg::Io(IoEvent::DragFinished {
        paths: vec![path(WIN_LEFT, "a")],
        error: None,
    }));
    assert_eq!(harness.log(), Vec::<String>::new());

    harness.send(Msg::Io(IoEvent::DragFinished {
        paths: vec![path(WIN_LEFT, "a")],
        error: Some(IoError::new("busy")),
    }));
    harness.send(Msg::Io(IoEvent::DragFinished {
        paths: vec![path(WIN_LEFT, "a"), path(WIN_LEFT, "b")],
        error: Some(IoError::new("busy")),
    }));
    assert_eq!(
        harness.log(),
        [
            format!("Cannot drag a from {WIN_LEFT}: busy"),
            format!("Cannot drag a, b from {WIN_LEFT}: busy"),
        ]
    );
}

#[test]
fn paste_files_copies_the_files_on_the_clipboard_into_the_active_pane() {
    let mut harness = three_files();
    harness.take_effects();

    harness.press("Alt+V");

    assert_eq!(
        harness.take_effects(),
        [Effect::ReadClipboardFiles {
            dest: PathBuf::from(LEFT)
        }]
    );
    let sources = vec![path("/x", "a"), path("/y", "b")];
    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Ok(sources.clone()),
    }));
    assert_eq!(
        harness.take_effects(),
        [Effect::StartOperation(OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Paths(sources),
            dest: Some(PathBuf::from(LEFT)),
            output: None,
        })]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Copying");
}

#[test]
fn a_paste_keeps_the_marks_of_the_pane_and_reads_again_only_where_it_pasted() {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Alt+V");
    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Ok(vec![path(RIGHT, "a"), path(RIGHT, "x")]),
    }));
    harness.take_effects();

    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed);

    assert_eq!(harness.marks(Side::Left), ["a"]);
    assert_eq!(harness.log(), [format!("Pasted a from {RIGHT} to {LEFT}")]);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir {
            side: Side::Left,
            location,
            ..
        }] if location.base == *LEFT
    ));
}

#[test]
fn paste_files_without_a_location_is_logged() {
    let mut harness = Harness::start_both_pending(Os::Linux, LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Esc");
    harness.press("Tab");
    harness.take_effects();

    harness.press("Alt+V");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot run paste_files: the pane has no location")
    );
}

#[test]
fn a_clipboard_without_files_is_logged() {
    let mut harness = three_files();
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Ok(Vec::new()),
    }));

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run paste_files: the clipboard has no files"]
    );
}

#[test]
fn a_clipboard_that_cannot_be_read_is_logged() {
    let mut harness = three_files();
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Err(IoError::new("busy")),
    }));

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), ["Cannot read the clipboard: busy"]);
}

#[test]
fn files_read_from_the_clipboard_during_an_operation_are_not_pasted() {
    let mut harness = copying();

    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Ok(vec![path(RIGHT, "x")]),
    }));
    assert_eq!(harness.take_effects(), vec![]);
    harness.finish(Outcome::Completed);

    assert_eq!(
        harness.log(),
        ["Cannot run paste_files: another command is in progress"]
    );
}

#[test]
fn files_read_from_the_clipboard_under_a_popup_are_not_pasted() {
    let mut harness = three_files();
    harness.press("K");
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::ClipboardFilesRead {
        dest: PathBuf::from(LEFT),
        result: Ok(vec![path(RIGHT, "x")]),
    }));

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run paste_files: another command is in progress"]
    );
}

#[test]
fn show_free_space_reads_the_volume_of_the_active_pane_and_logs_its_sizes() {
    let mut harness = three_files();
    harness.press("Tab");
    harness.take_effects();

    harness.press("Alt+I");

    assert_eq!(
        harness.take_effects(),
        [Effect::ReadFreeSpace {
            path: PathBuf::from(RIGHT)
        }]
    );
    harness.send(Msg::Io(IoEvent::FreeSpaceRead {
        path: PathBuf::from(RIGHT),
        result: Ok(FreeSpace {
            free: 123_456_789_012,
            total: 500_000_000_000,
        }),
    }));
    assert_eq!(
        harness.log(),
        [format!(
            "Free space on the volume containing {RIGHT}: 123,456,789,012 bytes (115GB) free, 500,000,000,000 bytes (466GB) total"
        )]
    );
}

#[test]
fn show_free_space_without_a_location_is_logged() {
    let mut harness = Harness::start_both_pending(Os::Linux, LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a")]);
    harness.press("Esc");
    harness.press("Tab");
    harness.take_effects();

    harness.press("Alt+I");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot run show_free_space: the pane has no location")
    );
}

#[test]
fn free_space_that_cannot_be_read_is_logged() {
    let mut harness = three_files();
    harness.take_effects();

    harness.send(Msg::Io(IoEvent::FreeSpaceRead {
        path: PathBuf::from(LEFT),
        result: Err(IoError::new("denied")),
    }));

    assert_eq!(
        harness.log(),
        [format!("Cannot read free space of {LEFT}: denied")]
    );
}

#[test]
fn copy_files_refuses_a_link_among_the_marks() {
    let mut harness = Harness::start(LEFT, RIGHT);
    let link = Entry {
        kind: EntryKind::Symlink { target: None },
        ..file("b")
    };
    harness.load(Side::Left, vec![file("a"), link]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("Alt+C");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot run copy_files: b in {} is a link, which cannot be put on the clipboard",
            shown_place(LEFT)
        )]
    );
}

#[test]
fn copy_files_on_windows_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));

    harness.press("Alt+C");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot run copy_files: notes. in {WIN_LEFT} has a name that ends with a dot or a space, \
             which Windows does not allow"
        ))
    );
}

#[test]
fn delete_on_windows_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));
    cursor_only(&mut harness);

    harness.press("D");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.popup().is_none());
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot run delete: notes. in {WIN_LEFT} has a name that ends with a dot or a space, \
             which Windows does not allow"
        ))
    );
}

#[test]
fn such_names_among_the_marks_refuse_the_whole_command_and_are_all_named() {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    harness.load(Side::Left, vec![file("a"), file("b."), file("c.")]);
    for _ in 0..4 {
        harness.press("Space");
    }
    harness.take_effects();

    harness.press("Shift+D");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot run trash: b., c. in {WIN_LEFT} have names that end with a dot or a space, \
             which Windows does not allow"
        )]
    );
}

#[test]
fn a_name_ending_with_a_dot_is_acted_on_outside_windows() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("notes.")]);
    cursor_only(&mut harness);
    harness.press("Down");

    harness.press("D");

    assert_eq!(harness.view().popup.unwrap().title, "Delete");
}

#[test]
fn shell_menu_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));

    harness.press("\\");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot run shell_menu: notes. in {WIN_LEFT} has a name that ends with a dot or a space, \
             which Windows does not allow"
        )]
    );
}

#[test]
fn rename_refuses_an_original_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));

    harness.press("R");

    assert!(harness.popup().is_none());
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot rename notes. in {WIN_LEFT}: ends with a dot or a space, \
             which Windows does not allow"
        )]
    );
}

#[test]
fn open_refuses_to_enter_a_directory_ending_with_a_dot() {
    let mut harness = windows_with(dir("notes."));

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.cursor_name(Side::Left), "notes.");
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot open {}: ends with a dot or a space, which Windows does not allow",
            path(WIN_LEFT, "notes.").display()
        )]
    );
}

#[test]
fn a_command_line_with_paths_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(file("notes."));

    harness.press("Shift+X");
    harness.edit("tool {paths}");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [format!(
            "Cannot run run_command_line: notes. in {WIN_LEFT} has a name that ends with a dot or a space, \
             which Windows does not allow"
        )]
    );
}

#[test]
fn a_command_line_is_not_refused_for_a_name_it_does_not_use() {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    harness.load(Side::Left, vec![file("a"), file("notes.")]);
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "notes.");

    harness.press("Shift+X");
    harness.edit("tool {marked_paths}");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::RunCommandLine),
            program: "tool".to_owned(),
            args: vec![path(WIN_LEFT, "a").into_os_string()],
            cwd: PathBuf::from(WIN_LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn commands_on_the_cursor_entry_refuse_a_name_ending_with_a_dot() {
    for (key, verb) in [
        ("V", "open"),
        ("Shift+V", "open"),
        ("Ctrl+Enter", "open"),
        ("E", "edit"),
        ("X", "run"),
    ] {
        let mut harness = windows_with(file("notes."));

        harness.press(key);

        assert_eq!(harness.take_effects(), vec![], "{key}");
        assert!(harness.popup().is_none(), "{key}");
        assert_eq!(
            harness.log(),
            [format!(
                "Cannot {verb} {}: ends with a dot or a space, which Windows does not allow",
                path(WIN_LEFT, "notes.").display()
            )],
            "{key}"
        );
    }
}

#[test]
fn open_alternative_with_a_line_that_uses_paths_refuses_a_name_ending_with_a_dot() {
    let mut harness = windows_with(dir("notes."));
    harness.config("[open_alternative]\ndir = \"alt {path}\"\n");
    harness.take_effects();

    harness.press("Shift+Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot open {}: ends with a dot or a space, which Windows does not allow",
            path(WIN_LEFT, "notes.").display()
        ))
    );
}

// Lets copy, move, delete, and trash act on the cursor row without marks.
fn cursor_only(harness: &mut Harness) {
    harness.config("[filelist]\nrequire_marks = false\n");
}

// The confirmation of deleting `count` marked files, its names in a list five
// rows high above the choices, every name measured at one row.
fn confirming_delete(count: usize) -> Harness {
    let names: Vec<String> = (0..count).map(|index| format!("f{index:02}")).collect();
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, names.iter().map(|name| file(name)).collect());
    harness.press("Down");
    for _ in 0..count {
        harness.press("Space");
    }
    harness.press("D");
    harness.send(Msg::PopupRows { rows: 3 });
    harness.send(Msg::PopupLineRows {
        area: Some(5),
        lines: (0..count).map(|index| (index, 1)).collect(),
    });
    harness.take_effects();
    harness
}

fn names_to_delete(harness: &Harness) -> Vec<String> {
    harness
        .view()
        .popup
        .and_then(|popup| popup.lines)
        .map(|lines| lines.shown.into_iter().map(|line| line.text).collect())
        .unwrap_or_default()
}

fn three_files() -> Harness {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness
}

fn windows_with(entry: Entry) -> Harness {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    harness.load(Side::Left, vec![entry]);
    harness.press("Down");
    harness.take_effects();
    harness
}

fn windows_files() -> Harness {
    let mut harness = Harness::start_on(Os::Windows, WIN_LEFT, WIN_RIGHT);
    harness.load(Side::Left, vec![file("a"), file("b"), file("c")]);
    harness.load(Side::Right, vec![file("r")]);
    harness.take_effects();
    harness
}

// A copy of `a` and `c` is running.
fn copying() -> Harness {
    let mut harness = three_files();
    harness.press("Down");
    harness.press("Space");
    harness.press("Down");
    harness.press("Space");
    harness.press("C");
    harness.take_effects();
    assert!(harness.popup().is_none());
    harness
}

// A copy is waiting for the answer to a conflict on `a`.
fn conflicting() -> Harness {
    let mut harness = copying();
    harness.operation(OperationEvent::Conflict {
        source: path(LEFT, "a"),
        dest: path(RIGHT, "a"),
    });
    assert!(matches!(harness.popup(), Some(Popup::Conflict(_))));
    harness
}

fn echo_clipboard(harness: &mut Harness, effect: Effect) {
    let Effect::Clipboard { about, .. } = effect else {
        panic!("not a clipboard effect: {effect:?}");
    };
    harness.send(Msg::Io(IoEvent::ClipboardSet { about, error: None }));
}
