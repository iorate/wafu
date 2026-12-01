use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::app::{Change, Effect, IoEvent, Msg, Os, Side, SpawnName};
use crate::command::Command;
use crate::entry::{Entry, EntryKind, TargetKind};
use crate::error::IoError;
use crate::external::CommandLine;
use crate::location::{ArchiveFormat, ArchivePath, Location, Passwords};
use crate::operation::{
    ArchiveEntries, ArchiveOutput, EntryFate, FailedOn, OperationEvent, OperationKind,
    OperationSpec, Outcome, Reply, Sources,
};
use crate::path::normalize;
use crate::test_support::{
    APP_NAME, CONFIG_PATH, Harness, LEFT, RIGHT, dir, executable, file, passwords, path, shown,
    shown_place,
};

const TEMP: &str = "/tmp/wafu/x1";

#[test]
fn enter_on_a_zip_watches_the_archive_and_shows_its_path() {
    let mut harness = outside();

    harness.press("Enter");

    let effects = harness.take_effects();
    assert_eq!(
        effects,
        vec![
            Effect::Watch {
                side: Side::Left,
                path: archive(),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: root(),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );

    harness.load(Side::Left, contents());

    assert_eq!(harness.view().left.path, root().to_string());
    assert_eq!(harness.view().title, format!("a.zip:/ - {APP_NAME}"));
    assert_eq!(
        harness.names(Side::Left),
        ["..", "docs", "b.txt", "inner.zip", "secret.txt"]
    );
    assert_eq!(harness.history(Side::Left), [shown_place(LEFT)]);
}

#[test]
fn enter_on_a_link_named_like_an_archive_opens_its_target_as_an_archive() {
    let mut harness = Harness::start(LEFT, RIGHT);
    let link = Entry {
        kind: EntryKind::Symlink {
            target: Some(TargetKind::File { executable: false }),
        },
        link_target: Some("target.bin".into()),
        ..file("link.zip")
    };
    harness.load(Side::Left, vec![link]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: path(LEFT, "link.zip"),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::archive_root(path(LEFT, "link.zip"), Some(ArchiveFormat::Zip)),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
}

#[test]
fn open_as_archive_opens_any_file_but_not_a_directory() {
    let mut harness = outside();
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+V");

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::archive_root(path(LEFT, "note.txt"), None)
    ));
    harness.press("Esc");
    harness.press("Up");
    harness.press("Up");
    harness.take_effects();

    harness.press("Shift+V");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.cursor_name(Side::Left), "d");
}

#[test]
fn open_as_archive_takes_the_format_of_a_known_extension() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a.tar.xz")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+V");

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location
                == Location::archive_root(path(LEFT, "a.tar.xz"), Some(ArchiveFormat::TarXz))
    ));
}

#[test]
fn moving_inside_an_archive_of_unknown_format_leaves_the_format_unknown() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("Shift+V");
    harness.load(Side::Left, vec![dir("docs")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![dir("deep")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    let unknown = Location::archive_root(path(LEFT, "note.txt"), None);
    harness.take_effects();

    harness.press("Backspace");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == unknown.child("docs")
    ));
    harness.load(Side::Left, vec![dir("deep")]);
    harness.take_effects();

    harness.press("/");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }] if *location == unknown
    ));
}

#[test]
fn open_as_archive_on_the_parent_row_of_an_archive_root_does_nothing() {
    let mut harness = inside();
    harness.press("Home");
    harness.take_effects();

    harness.press("Shift+V");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().left.path, root().to_string());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn directories_inside_an_archive_descend_and_backspace_returns_with_the_cursor() {
    let mut harness = inside();
    harness.press("Down");

    harness.press("Enter");

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Watch { path, .. }, Effect::ReadDir { location, .. }]
            if *path == archive() && *location == root().child("docs")
    ));
    harness.load(Side::Left, vec![file("x")]);
    assert_eq!(harness.view().left.path, "a.zip:/docs");
    assert_eq!(harness.names(Side::Left), ["..", "x"]);
    harness.take_effects();

    harness.press("Backspace");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }] if *location == root()
    ));
    harness.load(Side::Left, contents());

    assert_eq!(harness.cursor_name(Side::Left), "docs");
    assert_eq!(harness.history(Side::Left), [shown_place(LEFT)]);
}

#[test]
fn go_root_inside_an_archive_goes_to_the_archive_root_and_stays_there() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![dir("deep")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    harness.take_effects();

    harness.press("/");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { path, .. }, Effect::ReadDir { location, .. }]
            if *path == archive() && *location == root()
    ));
    harness.load(Side::Left, contents());
    assert_eq!(harness.view().left.path, root().to_string());
    assert_eq!(harness.cursor_name(Side::Left), "..");
    assert_eq!(harness.history(Side::Left), [shown_place(LEFT)]);
    harness.take_effects();

    harness.press("/");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { path, .. }, Effect::ReadDir { location, .. }]
            if *path == archive() && *location == root()
    ));
    harness.load(Side::Left, contents());
    assert_eq!(harness.view().left.path, root().to_string());
    assert_eq!(harness.history(Side::Left), [shown_place(LEFT)]);
}

#[test]
fn enter_on_an_archive_inside_an_archive_enters_it_and_backspace_returns_to_it() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "inner.zip");

    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: archive(),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: nested_root(),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, nested_contents());
    assert_eq!(harness.view().left.path, "a.zip:/inner.zip:/");

    harness.press("Backspace");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }] if *location == root()
    ));
    harness.load(Side::Left, contents());
    assert_eq!(harness.cursor_name(Side::Left), "inner.zip");
}

#[test]
fn the_password_for_a_move_is_sent_with_it_and_kept_once_the_listing_arrives() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    harness.press("Enter");
    harness.need_password(Side::Left, 0, false);
    harness.take_effects();
    harness.edit("pw");

    harness.press("Enter");

    assert!(harness.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::ReadDir { location, passwords: sent, .. }
            if *location == nested_root() && *sent == passwords(&[Some("pw")])
    )));
    assert_eq!(harness.archive_passwords(Side::Left), Passwords::default());
    harness.load(Side::Left, nested_contents());
    assert_eq!(
        harness.archive_passwords(Side::Left),
        passwords(&[Some("pw")])
    );
}

#[test]
fn esc_on_the_password_of_a_listing_leaves_the_pane_where_it_was() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    harness.press("Enter");
    harness.need_password(Side::Left, 0, false);
    harness.take_effects();

    harness.press("Esc");

    assert!(harness.popup().is_none());
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.log(), Vec::<String>::new());
    assert_eq!(harness.view().left.path, root().to_string());
}

#[test]
fn a_wrong_password_for_a_listing_is_asked_again_and_forgotten() {
    let mut harness = nested_with_password();
    harness.press("Down");
    harness.press("Enter");

    harness.need_password(Side::Left, 0, true);

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.message.as_deref(), Some("a.zip"));
    assert_eq!(popup.note.as_deref(), Some("Wrong password"));
    assert_eq!(harness.archive_passwords(Side::Left), Passwords::default());
}

#[test]
fn the_password_for_a_reload_is_kept_once_the_listing_arrives() {
    let mut harness = nested_with_password();
    harness.press(",");
    harness.need_password(Side::Left, 1, false);
    assert_eq!(
        harness.view().popup.unwrap().message.as_deref(),
        Some("inner.zip")
    );
    harness.take_effects();
    harness.edit("inner");

    harness.press("Enter");

    let both = passwords(&[Some("pw"), Some("inner")]);
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir { location, passwords: sent, .. }]
            if *location == nested_root() && *sent == both
    ));
    assert_eq!(
        harness.archive_passwords(Side::Left),
        passwords(&[Some("pw")])
    );
    harness.load(Side::Left, nested_contents());
    assert_eq!(harness.archive_passwords(Side::Left), both);
}

#[test]
fn moving_up_out_of_a_nested_archive_keeps_the_passwords_of_the_archives_above() {
    let mut harness = nested_with_password();
    harness.press(",");
    harness.need_password(Side::Left, 1, false);
    harness.edit("inner");
    harness.press("Enter");
    harness.load(Side::Left, nested_contents());
    harness.take_effects();

    harness.press("Backspace");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, passwords: sent, .. }]
            if *location == root() && *sent == passwords(&[Some("pw")])
    ));
}

#[test]
fn opening_another_archive_in_the_same_archive_keeps_its_password() {
    let mut harness = nested_with_password();
    harness.press("Backspace");
    harness.load(Side::Left, contents());
    harness.press("Up");
    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    harness.take_effects();

    harness.press("Shift+V");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, passwords: sent, .. }]
            if *location == root().nested_root("b.txt", None)
                && *sent == passwords(&[Some("pw")])
    ));
}

#[test]
fn leaving_the_archive_drops_the_passwords_from_the_listing() {
    let mut harness = nested_with_password();
    harness.press("Backspace");
    harness.load(Side::Left, contents());
    harness.take_effects();

    harness.press("Backspace");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, passwords: sent, .. }]
            if *location == Location::new(PathBuf::from(LEFT)) && *sent == Passwords::default()
    ));
}

#[test]
fn sync_carries_the_passwords_with_the_location() {
    let mut harness = nested_with_password();

    harness.press("Shift+O");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [.., Effect::ReadDir { side: Side::Right, location, passwords: sent, .. }]
            if *location == nested_root() && *sent == passwords(&[Some("pw")])
    ));
}

#[test]
fn swap_carries_the_passwords_with_the_locations() {
    let mut harness = nested_with_password();

    harness.press("?");
    harness.edit("swap_panes");
    harness.press("Enter");

    assert!(harness.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::ReadDir { side: Side::Right, location, passwords: sent, .. }
            if *location == nested_root() && *sent == passwords(&[Some("pw")])
    )));
}

#[test]
fn a_move_that_needs_a_password_watches_and_reads_where_the_pane_is_again() {
    let mut harness = syncing_from_another_archive();

    harness.need_password(Side::Left, 0, true);

    let effects = harness.take_effects();
    assert!(effects.contains(&Effect::Watch {
        side: Side::Left,
        path: path(LEFT, "c.zip"),
    }));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::ReadDir { side: Side::Left, location, .. } if *location == c_root()
    )));
}

#[test]
fn a_wrong_password_for_another_file_keeps_the_password_of_where_the_pane_is() {
    let mut harness = syncing_from_another_archive();

    harness.need_password(Side::Left, 0, true);

    assert_eq!(
        harness.archive_passwords(Side::Left),
        passwords(&[Some("c")])
    );
}

#[test]
fn a_listing_that_needs_a_password_during_an_operation_fails_without_asking() {
    let mut harness = copying_inside();
    harness.changed(Side::Left);

    harness.need_password(Side::Left, 0, false);

    assert_eq!(harness.view().popup.unwrap().title, "Copying");
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some(
            format!(
                "Cannot read {}: a password is required",
                archive().display()
            )
            .as_str()
        )
    );
    harness.take_effects();
    harness.press("Esc");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
}

#[test]
fn a_listing_that_needs_a_password_behind_a_popup_fails_and_forgets_a_wrong_one() {
    let mut harness = nested_with_password();
    harness.press("?");
    harness.changed(Side::Left);

    harness.need_password(Side::Left, 0, true);

    assert_eq!(harness.view().popup.unwrap().title, "Palette");
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some(format!("Cannot read {}: wrong password", archive().display()).as_str())
    );
    assert_eq!(harness.archive_passwords(Side::Left), Passwords::default());
}

#[test]
fn a_nested_archive_that_cannot_be_read_is_logged_by_its_own_path() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Shift+V");

    harness.fail_load(Side::Left, "unknown archive format");

    assert_eq!(
        harness.log(),
        ["Cannot read a.zip:/b.txt: unknown archive format"]
    );
}

#[test]
fn open_as_archive_on_a_link_inside_an_archive_is_refused() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.press("Down");
    harness.enter_archive(Side::Left, vec![link("link.zip")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+V");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot open a.zip:/link.zip: a link inside an archive leads nowhere until extracted"]
    );
}

#[test]
fn browse_inside_an_archive_starts_at_the_directory_holding_it() {
    let mut harness = inside();

    harness.press("T");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::PickDirectory {
            dir: PathBuf::from(LEFT),
            request: harness.latest_browse(),
        }]
    );
}

#[test]
fn commands_that_change_things_are_refused_on_the_parent_row_of_a_nested_archive_root() {
    let mut harness = nested();

    harness.press("R");

    assert!(harness.popup().is_none());
    assert_eq!(
        harness.log(),
        ["Cannot run rename: not available inside an archive"]
    );
}

#[test]
fn enter_on_a_link_named_like_an_archive_inside_an_archive_is_refused() {
    let mut harness = outside();
    harness.enter_archive(Side::Left, vec![link("link.zip")]);
    harness.press("Down");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "link.zip");

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().left.path, root().to_string());
    assert_eq!(
        harness.log(),
        ["Cannot open a.zip:/link.zip: a link inside an archive leads nowhere until extracted"]
    );
}

#[test]
fn commands_that_change_things_are_refused_inside_an_archive() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");

    for key in [
        "M",
        "D",
        "Shift+D",
        "R",
        "Shift+R",
        "Ctrl+Shift+R",
        "K",
        "Shift+E",
        "P",
    ] {
        harness.press(key);
    }
    harness.press("?");
    harness.edit("new_file");
    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.popup().is_none());
    assert_eq!(
        harness.log(),
        [
            "Cannot run move: not available inside an archive",
            "Cannot run delete: not available inside an archive",
            "Cannot run trash: not available inside an archive",
            "Cannot run rename: not available inside an archive",
            "Cannot run rename_replace: not available inside an archive",
            "Cannot run rename_template: not available inside an archive",
            "Cannot run new_dir: not available inside an archive",
            "Cannot run new_text: not available inside an archive",
            "Cannot run compress: not available inside an archive",
            "Cannot run new_file: not available inside an archive",
        ]
    );
}

#[test]
fn size_calculations_are_refused_inside_an_archive() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");

    harness.press("Shift+I");
    harness.press("I");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [
            "Cannot run calculate_size: not available inside an archive",
            "Cannot run calculate_size_on_disk: not available inside an archive",
        ]
    );
}

#[test]
fn show_free_space_is_refused_inside_an_archive() {
    let mut harness = inside();
    harness.take_effects();

    harness.press("Ctrl+Shift+I");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run show_free_space: not available inside an archive"]
    );
}

#[test]
fn find_is_refused_inside_an_archive() {
    let mut harness = inside();

    harness.press("Shift+F");

    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.log(),
        ["Cannot run find: not available inside an archive"]
    );
}

#[test]
fn right_click_inside_an_archive_on_windows_is_refused() {
    let mut harness = Harness::start_on(Os::Windows, r"C:\Users\me", r"D:\");
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.press("Down");
    harness.enter_archive(Side::Left, contents());
    harness.take_effects();

    harness.right_click(Side::Left, 2);

    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run shell_menu: not available inside an archive"]
    );
}

#[test]
fn drag_inside_an_archive_on_windows_is_refused() {
    let mut harness = Harness::start_on(Os::Windows, r"C:\Users\me", r"D:\");
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.press("Down");
    harness.enter_archive(Side::Left, contents());
    harness.take_effects();

    harness.drag(Side::Left, 2);

    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot drag: not available inside an archive"]
    );
}

#[test]
fn a_name_ending_with_a_dot_inside_an_archive_on_windows_is_not_refused() {
    let mut harness = Harness::start_on(Os::Windows, r"C:\Users\me", r"D:\");
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.press("Down");
    harness.enter_archive(Side::Left, vec![file("notes.")]);
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("C");

    assert!(harness.start_operation().is_some());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn nothing_can_be_sent_into_an_archive_on_the_other_side() {
    let mut harness = inside();
    harness.press("Tab");
    harness.load(Side::Right, vec![file("r.txt")]);
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    for key in ["C", "M", "U", "P"] {
        harness.press(key);
    }

    assert_eq!(harness.take_effects(), vec![]);
    assert!(harness.popup().is_none());
    assert_eq!(
        harness.log(),
        [
            "Cannot run copy: the other pane is inside an archive",
            "Cannot run move: the other pane is inside an archive",
            "Cannot run extract: the other pane is inside an archive",
            "Cannot run compress: the other pane is inside an archive",
        ]
    );
}

#[test]
fn copy_inside_an_archive_extracts_the_marked_entries_to_the_other_side() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("C");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Entries(entries(&["b.txt", "inner.zip"], None)),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })
    );
    assert_eq!(harness.view().popup.unwrap().title, "Copying");

    harness.operation(OperationEvent::ItemDone { index: 0 });
    assert_eq!(harness.marks(Side::Left), ["inner.zip"]);

    harness.finish(Outcome::Completed { skipped: 0 });

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Copied 1 of 2 items (b.txt) from a.zip:/ to {}",
            shown_place(RIGHT)
        ))
    );
    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::ReadDir { side: Side::Left, location, .. }, Effect::ReadDir { side: Side::Right, .. }]
            if *location == root()
    ));
}

#[test]
fn a_skipped_entry_is_logged_at_the_end_and_keeps_its_mark() {
    let mut harness = copying_inside();

    harness.operation(OperationEvent::Entry {
        item: 0,
        path: PathBuf::from("b.txt"),
        dest: PathBuf::from(RIGHT),
        fate: EntryFate::Unwritable(IoError::new("the entry name is unsafe")),
    });
    assert_eq!(harness.log(), Vec::<String>::new());
    harness.finish(Outcome::Completed { skipped: 1 });

    assert_eq!(
        harness.log(),
        [format!(
            "Skipped b.txt from a.zip:/ to {RIGHT}: the entry name is unsafe"
        )]
    );
    assert_eq!(harness.marks(Side::Left), ["b.txt"]);
}

#[test]
fn extract_unpacks_the_targets_into_the_other_side() {
    let mut harness = outside();
    harness.take_effects();

    harness.press("U");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Extract { into_dir: true },
            sources: Sources::Paths(vec![archive()]),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })
    );
    assert_eq!(harness.view().popup.unwrap().title, "Extracting");

    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed { skipped: 0 });

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Extracted a.zip from {} to {}",
            shown_place(LEFT),
            shown_place(RIGHT)
        ))
    );
}

#[test]
fn extract_inside_an_archive_unpacks_the_archive_entries_into_the_other_side() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");

    harness.press("U");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Extract { into_dir: true },
            sources: Sources::Entries(entries(&["inner.zip"], None)),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })
    );
}

#[test]
fn extract_unpacks_straight_into_the_other_side_when_configured() {
    let mut harness =
        Harness::start_with_config(LEFT, RIGHT, "[filelist]\nextract_creates_dir = false\n");
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.load(Side::Right, Vec::new());
    harness.press("Down");
    harness.take_effects();

    harness.press("U");

    assert_eq!(
        harness.start_operation().map(|spec| spec.kind),
        Some(OperationKind::Extract { into_dir: false })
    );
}

#[test]
fn extract_here_unpacks_the_targets_into_the_same_side() {
    let mut harness = outside();

    harness.press("Shift+U");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Extract { into_dir: true },
            sources: Sources::Paths(vec![archive()]),
            dest: Some(PathBuf::from(LEFT)),
            output: None,
        })
    );
}

#[test]
fn extract_here_on_the_parent_row_of_an_archive_root_is_refused() {
    let mut harness = inside();

    harness.press("Shift+U");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run extract_here: not available inside an archive"]
    );
}

#[test]
fn compress_here_puts_the_archive_in_the_same_side() {
    let mut harness = outside();

    harness.press("Shift+P");
    assert_eq!(harness.view().popup.unwrap().title, "Compress (here)");
    harness.press("Enter");

    assert_eq!(
        harness.start_operation().map(|spec| spec.dest),
        Some(Some(PathBuf::from(LEFT)))
    );
}

#[test]
fn compress_here_on_the_parent_row_of_an_archive_root_is_refused() {
    let mut harness = inside();

    harness.press("Shift+P");

    assert_eq!(harness.view().popup, None);
    assert_eq!(
        harness.log(),
        ["Cannot run compress_here: not available inside an archive"]
    );
}

#[test]
fn compress_on_the_parent_row_offers_the_directory_itself() {
    let mut harness = outside();
    harness.press("Home");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("P");
    assert_eq!(harness.popup_fields(), ["user.zip", ""]);
    harness.press("Enter");

    assert_eq!(
        harness.start_operation().map(|spec| spec.sources),
        Some(Sources::Paths(vec![PathBuf::from(LEFT)]))
    );
}

#[test]
fn copy_on_the_parent_row_of_an_archive_root_copies_the_archive_file() {
    let mut harness = inside();
    harness.config("[filelist]\nrequire_marks = false\n");
    harness.press("Home");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("C");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Copy,
            sources: Sources::Paths(vec![archive()]),
            dest: Some(PathBuf::from(RIGHT)),
            output: None,
        })
    );
}

#[test]
fn rename_on_the_parent_row_of_an_archive_root_renames_the_archive_and_follows_it() {
    let mut harness = inside();
    harness.press("Home");
    harness.take_effects();

    harness.press("R");
    assert_eq!(harness.popup_fields(), ["a.zip"]);
    assert_eq!(harness.view().popup.unwrap().fields[0].select, Some((0, 1)));
    harness.edit("b.zip");
    harness.press("Enter");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Rename {
            from: archive(),
            to: path(LEFT, "b.zip"),
        }]
    );

    harness.changed_result(
        Change::Renamed {
            from: archive(),
            to: path(LEFT, "b.zip"),
        },
        None,
    );
    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::archive_root(path(LEFT, "b.zip"), Some(ArchiveFormat::Zip))
    ));
}

#[test]
fn edit_on_the_parent_row_of_an_archive_root_opens_the_archive_file() {
    let mut harness = inside();
    harness.press("Home");
    harness.take_effects();

    harness.press("E");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Editor,
            program: "xdg-open".to_owned(),
            args: vec![archive().into_os_string()],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn compress_asks_for_the_name_and_a_password_in_one_popup() {
    let mut harness = outside();
    harness.press("Down");
    harness.take_effects();

    harness.press("P");

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Compress");
    assert_eq!(popup.message, None);
    assert_eq!(
        popup.note.as_deref(),
        Some("Formats: zip, tar, tar.gz, tar.bz2, tar.xz; only zip takes a password")
    );
    let labels: Vec<&str> = popup.fields.iter().map(|field| field.label).collect();
    assert_eq!(labels, ["Name", "Password"]);
    assert_eq!(harness.popup_fields(), ["note.txt.zip", ""]);
    assert_eq!(popup.fields[0].select, Some((0, 8)));
    assert!(!popup.fields[0].secret);
    assert!(popup.fields[1].secret);

    harness.press("Enter");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::Compress,
            sources: Sources::Paths(vec![path(LEFT, "note.txt")]),
            dest: Some(PathBuf::from(RIGHT)),
            output: Some(ArchiveOutput {
                format: ArchiveFormat::Zip,
                name: "note.txt.zip".into(),
                password: None,
            }),
        })
    );
    assert_eq!(harness.view().popup.unwrap().title, "Compressing");

    harness.operation(OperationEvent::Output {
        path: path(RIGHT, "note.txt (2).zip"),
        replace: false,
    });
    harness.finish(Outcome::Completed { skipped: 0 });

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Compressed note.txt from {} to {}",
            shown_place(LEFT),
            path(RIGHT, "note.txt (2).zip").display()
        ))
    );
}

#[test]
fn a_compression_whose_output_was_kept_names_the_output_asked_for() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.press("Enter");
    assert!(harness.start_operation().is_some());

    harness.finish(Outcome::Completed { skipped: 1 });

    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Skipped note.txt from {} to {}: already exists",
            shown_place(LEFT),
            shown(RIGHT, "note.txt.zip")
        ))
    );
}

#[test]
fn compress_takes_the_password_typed_in_the_second_field() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.edit("backup.zip");
    harness.edit_field(1, "hunter2");
    harness.take_effects();

    harness.press("Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.output,
        Some(ArchiveOutput {
            format: ArchiveFormat::Zip,
            name: "backup.zip".into(),
            password: Some("hunter2".to_owned()),
        })
    );
}

#[test]
fn compress_refuses_a_name_whose_extension_names_no_format() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.edit("backup.bak");
    harness.take_effects();

    harness.press("Enter");

    assert!(harness.popup().is_none());
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot compress note.txt from {} to {}: unknown archive format",
            shown_place(LEFT),
            shown(RIGHT, "backup.bak")
        ))
    );
}

#[test]
fn compress_refuses_a_name_that_is_a_path() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.edit("../backup.zip");
    harness.take_effects();

    harness.press("Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot compress note.txt from {} to {}: contains a separator",
            shown_place(LEFT),
            path(&shown_place(RIGHT), "../backup.zip").display()
        ))
    );
}

#[test]
fn compress_takes_the_format_from_the_extension_typed() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.edit("backup.tar.gz");
    harness.take_effects();

    harness.press("Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.output,
        Some(ArchiveOutput {
            format: ArchiveFormat::TarGz,
            name: "backup.tar.gz".into(),
            password: None,
        })
    );
}

#[test]
fn compress_refuses_a_password_for_a_tar() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.edit("backup.tar.gz");
    harness.edit_field(1, "hunter2");
    harness.take_effects();

    harness.press("Enter");

    assert!(harness.popup().is_none());
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log().last().cloned(),
        Some(format!(
            "Cannot compress note.txt from {} to {}: only zip takes a password",
            shown_place(LEFT),
            shown(RIGHT, "backup.tar.gz")
        ))
    );
}

#[test]
fn compress_takes_the_directories_of_both_panes_when_the_popup_was_opened() {
    let mut harness = outside();
    harness.press("Down");
    harness.press("P");
    harness.vanish(Side::Left, "/home", vec![file("note.txt")]);
    harness.vanish(Side::Right, "/", vec![]);
    assert_eq!(harness.view().left.path, shown_place("/home"));
    assert_eq!(harness.view().right.path, shown_place("/"));

    harness.press("Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.sources, Sources::Paths(vec![path(LEFT, "note.txt")]));
    assert_eq!(spec.dest, Some(PathBuf::from(RIGHT)));
}

#[test]
fn compress_names_the_archive_after_the_directory_for_several_targets() {
    let mut harness = outside();
    harness.press("Space");
    harness.press("Space");
    harness.take_effects();

    harness.press("P");

    assert_eq!(harness.popup_fields(), ["user.zip", ""]);
    harness.press("Esc");
    assert!(harness.popup().is_none());
    assert_eq!(harness.take_effects(), vec![]);

    harness.press("Down");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "d");
    harness.press("A");
    harness.press("P");

    assert_eq!(harness.popup_fields(), ["d.zip", ""]);
}

#[test]
fn compress_at_the_root_falls_back_to_a_fixed_name() {
    let mut harness = Harness::start("/", RIGHT);
    harness.load(Side::Left, vec![file("x"), file("y")]);
    harness.press("Space");
    harness.press("Space");

    harness.press("P");

    assert_eq!(harness.popup_fields(), ["archive.zip", ""]);
}

#[test]
fn compress_with_an_empty_name_just_closes() {
    let mut harness = outside();
    harness.press("P");
    harness.edit("");
    harness.take_effects();

    harness.press("Enter");

    assert!(harness.popup().is_none());
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn a_password_is_asked_once_and_remembered_inside_the_archive() {
    let mut harness = copying_inside();

    harness.operation(OperationEvent::NeedPassword {
        archive: archive(),
        level: 0,
        retry: false,
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.title, "Password");
    assert_eq!(popup.message.as_deref(), Some("a.zip"));
    assert!(popup.fields[0].secret);

    harness.press("Enter");
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(harness.view().popup.unwrap().title, "Password");

    harness.edit("pw");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Password("pw".to_owned()))]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Copying");

    harness.finish(Outcome::Completed { skipped: 0 });
    harness.take_effects();
    harness.press("C");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.sources,
        Sources::Entries(entries(&["b.txt"], Some("pw")))
    );
}

#[test]
fn a_password_typed_for_an_archive_being_extracted_is_not_remembered() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    harness.press("U");
    harness.operation(OperationEvent::NeedPassword {
        archive: "a.zip:/inner.zip".into(),
        level: 1,
        retry: false,
    });
    harness.edit("pw");

    harness.press("Enter");

    assert_eq!(harness.archive_passwords(Side::Left), Passwords::default());
}

#[test]
fn the_parent_row_of_a_nested_archive_root_is_extracted_without_the_nested_archive_password() {
    let mut harness = nested();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.press("C");
    harness.operation(OperationEvent::NeedPassword {
        archive: "a.zip:/inner.zip".into(),
        level: 1,
        retry: false,
    });
    harness.edit("pw");
    harness.press("Enter");
    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed { skipped: 0 });
    harness.press("Home");
    harness.take_effects();

    harness.press("U");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.sources,
        Sources::Entries(entries(&["inner.zip"], None))
    );
}

#[test]
fn a_password_request_during_the_quit_confirmation_waits_behind_it() {
    let mut harness = copying_inside();
    harness.send(Msg::CloseRequested);

    harness.operation(OperationEvent::NeedPassword {
        archive: archive(),
        level: 0,
        retry: false,
    });

    assert_eq!(harness.view().popup.unwrap().title, "Quit");
    harness.press("N");
    assert_eq!(harness.view().popup.unwrap().title, "Password");
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn a_wrong_password_is_asked_again_and_forgotten() {
    let mut harness = copying_inside();
    harness.operation(OperationEvent::NeedPassword {
        archive: archive(),
        level: 0,
        retry: false,
    });
    harness.edit("bad");
    harness.press("Enter");
    harness.take_effects();

    harness.operation(OperationEvent::NeedPassword {
        archive: archive(),
        level: 0,
        retry: true,
    });

    let popup = harness.view().popup.unwrap();
    assert_eq!(popup.message.as_deref(), Some("a.zip"));
    assert_eq!(popup.note.as_deref(), Some("Wrong password"));

    harness.press("Esc");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Cancel)]
    );
    assert_eq!(harness.view().popup.unwrap().title, "Cancelling");

    harness.finish(Outcome::Cancelled);
    harness.take_effects();
    harness.press("C");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.sources, Sources::Entries(entries(&["b.txt"], None)));
}

#[test]
fn a_wrong_password_for_a_nested_archive_being_extracted_keeps_the_one_the_pane_knows() {
    let mut harness = nested();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.press("C");
    harness.operation(OperationEvent::NeedPassword {
        archive: "a.zip:/inner.zip".into(),
        level: 1,
        retry: false,
    });
    harness.edit("pw");
    harness.press("Enter");
    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed { skipped: 0 });
    harness.press("Home");
    harness.press("U");
    harness.operation(OperationEvent::NeedPassword {
        archive: "a.zip:/inner.zip".into(),
        level: 1,
        retry: false,
    });
    harness.edit("bad");
    harness.press("Enter");

    harness.operation(OperationEvent::NeedPassword {
        archive: "a.zip:/inner.zip".into(),
        level: 1,
        retry: true,
    });

    assert_eq!(
        harness.archive_passwords(Side::Left),
        passwords(&[None, Some("pw")])
    );
}

#[test]
fn edit_inside_an_archive_extracts_to_a_temporary_directory_and_then_starts_the_editor() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.take_effects();

    harness.press("E");

    assert_eq!(
        harness.start_operation(),
        Some(OperationSpec {
            kind: OperationKind::ExtractToTemp,
            sources: Sources::Entries(entries(&["b.txt"], None)),
            dest: None,
            output: None,
        })
    );
    assert_eq!(harness.view().popup.unwrap().title, "Extracting");

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::ReadDir { .. }, Effect::Spawn { program, args, cwd, extracted_from, .. }]
            if program == "xdg-open"
                && *args == vec![path(TEMP, "b.txt").into_os_string()]
                && cwd == Path::new(LEFT)
                && *extracted_from == Some(root())
    ));
    assert!(harness.popup().is_none());
    assert_eq!(harness.log(), Vec::<String>::new());
}

#[test]
fn edit_inside_an_archive_keeps_the_marks_of_the_extracted_entries() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("E");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.operation(OperationEvent::ItemDone { index: 0 });
    harness.finish(Outcome::Completed { skipped: 0 });

    assert_eq!(harness.marks(Side::Left), ["b.txt"]);
}

#[test]
fn open_alternative_inside_an_archive_extracts_the_cursor_entry_alone_and_then_starts() {
    let mut harness = inside();
    harness.config("[open_alternative.extensions]\ntxt = \"view {path}\"\n");
    harness.press("Down");
    harness.press("Space");
    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    harness.take_effects();

    harness.press("Shift+Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.kind, OperationKind::ExtractToTemp);
    assert_eq!(spec.sources, Sources::Entries(entries(&["b.txt"], None)));

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::ReadDir { .. }, Effect::Spawn { name, program, args, cwd, .. }]
            if *name == SpawnName::Command(Command::OpenAlternative)
                && program == "view"
                && *args == vec![path(TEMP, "b.txt").into_os_string()]
                && cwd == Path::new(LEFT)
    ));
}

#[test]
fn open_alternative_inside_an_archive_with_a_line_without_paths_starts_at_once() {
    let mut harness = inside();
    harness.config("[open_alternative]\ndir = \"term -n\"\n");
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::OpenAlternative),
            program: "term".to_owned(),
            args: vec![OsString::from("-n")],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn open_alternative_on_the_parent_row_of_an_archive_root_starts_on_the_archive_file() {
    let mut harness = inside();
    harness.config("[open_alternative.extensions]\nzip = \"z {path}\"\n");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("Shift+Enter");

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Spawn { program, args, .. }]
            if program == "z" && *args == vec![archive().into_os_string()]
    ));
}

#[test]
fn open_alternative_on_a_link_inside_an_archive_does_what_open_does() {
    let mut harness = outside();
    harness.config("[open_alternative.extensions]\ntxt = \"view {path}\"\n");
    harness.enter_archive(Side::Left, vec![link("link.txt")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Shift+Enter");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        [
            format!("Reloaded {CONFIG_PATH}"),
            "Cannot open a.zip:/link.txt: a link inside an archive leads nowhere until extracted"
                .to_owned(),
        ]
    );
}

#[test]
fn open_with_os_inside_an_archive_extracts_the_cursor_entry() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("Ctrl+Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.kind, OperationKind::ExtractToTemp);
    assert_eq!(
        spec.sources,
        Sources::Entries(entries(&["inner.zip"], None))
    );

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::ReadDir { .. }, Effect::OpenWithOs(path)] if *path == self::path(TEMP, "inner.zip")
    ));
}

#[test]
fn an_extracted_entry_that_cannot_be_opened_is_named_where_it_is_in_the_archive() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.press("Ctrl+Enter");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    harness.send(Msg::Io(IoEvent::Opened {
        path: path(TEMP, "inner.zip"),
        error: Some(IoError::new("no application")),
    }));

    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot open a.zip:/inner.zip: no application")
    );
}

#[test]
fn open_with_os_on_the_parent_row_of_an_archive_root_opens_the_archive_file() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Space");
    harness.press("Home");
    harness.take_effects();

    harness.press("Ctrl+Enter");

    assert_eq!(harness.take_effects(), vec![Effect::OpenWithOs(archive())]);
    assert_eq!(harness.cursor_name(Side::Left), "..");
}

#[test]
fn edit_and_open_with_os_on_a_link_inside_an_archive_are_refused() {
    for (key, verb) in [("E", "edit"), ("Ctrl+Enter", "open")] {
        let mut harness = outside();
        harness.enter_archive(Side::Left, vec![link("link.txt")]);
        harness.press("Down");
        assert_eq!(harness.cursor_name(Side::Left), "link.txt");
        harness.take_effects();

        harness.press(key);

        assert_eq!(harness.start_operation(), None, "{key}");
        assert_eq!(
            harness.log(),
            [format!(
                "Cannot {verb} a.zip:/link.txt: a link inside an archive leads nowhere until extracted",
            )],
            "{key}"
        );
    }
}

#[test]
fn enter_on_an_executable_zip_enters_it() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![executable("a.zip")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("Enter");

    assert!(harness.take_effects().contains(&Effect::Watch {
        side: Side::Left,
        path: archive(),
    }));
    assert!(harness.popup().is_none());
}

#[test]
fn run_inside_an_archive_extracts_the_cursor_entry_alone_and_then_opens_the_dialog() {
    let mut harness = outside();
    harness.enter_archive(Side::Left, vec![file("b.txt"), executable("tool")]);
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("X");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.kind, OperationKind::ExtractToTemp);
    assert_eq!(spec.sources, Sources::Entries(entries(&["tool"], None)));
    assert!(harness.popup().is_none());

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let field = &harness.view().popup.unwrap().fields[0];
    let line = CommandLine::parse(&field.text, Os::Linux).unwrap();
    assert_eq!(line.program(), path(TEMP, "tool").to_string_lossy());
    assert_eq!(field.select, Some((field.text.len(), field.text.len())));
}

#[test]
fn a_line_run_from_the_dialog_after_an_extraction_names_where_the_entry_was() {
    let mut harness = outside();
    harness.enter_archive(Side::Left, vec![file("b.txt"), executable("tool")]);
    harness.press("Down");
    harness.press("X");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });
    harness.take_effects();

    harness.edit("other -n");
    harness.press("Enter");

    let effects = harness.take_effects();
    assert!(matches!(
        effects.as_slice(),
        [Effect::Spawn { program, extracted_from, .. }]
            if program == "other" && *extracted_from == Some(root())
    ));
}

#[test]
fn run_on_a_link_inside_an_archive_is_refused() {
    let mut harness = outside();
    harness.enter_archive(Side::Left, vec![link("link")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("X");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run a.zip:/link: a link inside an archive leads nowhere until extracted"]
    );
}

#[test]
fn run_command_line_inside_an_archive_without_paths_starts_at_once_in_the_directory_holding_it() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Space");

    harness.press("Shift+X");
    harness.edit("tool {dir}");
    harness.press("Enter");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::RunCommandLine),
            program: "tool".to_owned(),
            args: vec![OsString::from(shown_place(LEFT))],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
}

#[test]
fn run_command_line_inside_an_archive_with_paths_extracts_them_and_then_starts() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");

    harness.press("Shift+X");
    harness.edit("tool {paths}");
    harness.press("Enter");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.kind, OperationKind::ExtractToTemp);

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    assert_eq!(
        harness.take_effects().last(),
        Some(&Effect::Spawn {
            name: SpawnName::Command(Command::RunCommandLine),
            program: "tool".to_owned(),
            args: vec![path(TEMP, "b.txt").into_os_string()],
            cwd: PathBuf::from(LEFT),
            extracted_from: Some(root()),
        })
    );
}

#[test]
fn an_external_command_with_the_cursor_path_inside_an_archive_extracts_the_cursor_entry_alone() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {cursor_path} {dir} {other_dir}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "inner.zip");

    harness.press("F2");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.sources,
        Sources::Entries(entries(&["inner.zip"], None))
    );

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    let Some(Effect::Spawn {
        program, args, cwd, ..
    }) = effects.last()
    else {
        panic!("expected Spawn, got {effects:?}");
    };
    assert_eq!(program, "show");
    assert_eq!(
        *args,
        vec![
            path(TEMP, "inner.zip").into_os_string(),
            OsString::from(shown_place(LEFT)),
            OsString::from(shown_place(RIGHT)),
        ]
    );
    assert_eq!(*cwd, PathBuf::from(LEFT));
}

#[test]
fn an_external_command_with_the_marked_paths_inside_an_archive_extracts_the_marks_alone() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {marked_paths}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.take_effects();

    harness.press("F2");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.sources, Sources::Entries(entries(&["b.txt"], None)));

    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    let Some(Effect::Spawn { args, .. }) = effects.last() else {
        panic!("expected Spawn, got {effects:?}");
    };
    assert_eq!(*args, vec![path(TEMP, "b.txt").into_os_string()]);
}

#[test]
fn an_external_command_on_the_parent_row_of_an_archive_root_passes_the_archive_file() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {paths}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("F2");

    assert_eq!(
        harness.take_effects(),
        vec![Effect::Spawn {
            name: SpawnName::Command(Command::External("show".to_owned())),
            program: "show".into(),
            args: vec![archive().into_os_string()],
            cwd: PathBuf::from(LEFT),
            extracted_from: None,
        }]
    );
    assert!(harness.popup().is_none());
}

#[test]
fn an_external_command_on_the_parent_row_inside_a_directory_extracts_the_directory() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {paths}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("F2");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.sources, Sources::Entries(entries(&["docs"], None)));
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    let Some(Effect::Spawn { args, .. }) = effects.last() else {
        panic!("expected Spawn, got {effects:?}");
    };
    assert_eq!(*args, vec![path(TEMP, "docs").into_os_string()]);
}

#[test]
fn an_external_command_on_the_parent_row_with_marks_extracts_the_marks_alone() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {paths}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Home");
    harness.take_effects();
    assert_eq!(harness.cursor_name(Side::Left), "..");

    harness.press("F2");

    let spec = harness.start_operation().unwrap();
    assert_eq!(
        spec.sources,
        Sources::Entries(ArchiveEntries {
            archive: archive(),
            path: ArchivePath {
                outer: Vec::new(),
                format: Some(ArchiveFormat::Zip),
                inner: vec!["docs".to_owned()],
            },
            names: vec!["x".to_owned()],
            passwords: Passwords::default(),
        })
    );
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    let Some(Effect::Spawn { args, .. }) = effects.last() else {
        panic!("expected Spawn, got {effects:?}");
    };
    assert_eq!(*args, vec![path(TEMP, "x").into_os_string()]);
}

#[test]
fn an_external_command_with_the_cursor_path_on_the_parent_row_with_marks_extracts_the_directory() {
    let mut harness = inside();
    harness.config(
        "[commands.show]\ncommand_line = \"show {cursor_path}\"\n[keys.filelist]\n\"F2\" = \"$show\"\n",
    );
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Home");
    harness.take_effects();

    harness.press("F2");

    let spec = harness.start_operation().unwrap();
    assert_eq!(spec.sources, Sources::Entries(entries(&["docs"], None)));
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.finish(Outcome::Completed { skipped: 0 });

    let effects = harness.take_effects();
    let Some(Effect::Spawn { args, .. }) = effects.last() else {
        panic!("expected Spawn, got {effects:?}");
    };
    assert_eq!(*args, vec![path(TEMP, "docs").into_os_string()]);
}

#[test]
fn an_external_command_on_a_link_inside_an_archive_is_refused() {
    let mut harness = outside();
    harness.config(
        "[commands.view]\ncommand_line = \"view {paths}\"\n[keys.filelist]\nF9 = \"$view\"\n",
    );
    harness.enter_archive(Side::Left, vec![link("link.txt")]);
    harness.press("Down");
    harness.take_effects();

    harness.press("F9");

    assert_eq!(
        harness.log(),
        [
            format!("Reloaded {CONFIG_PATH}"),
            "Cannot run $view: link.txt in a.zip:/ is a link inside an archive, \
             which leads nowhere until extracted"
                .to_owned(),
        ]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn an_external_command_with_a_link_among_the_marks_inside_an_archive_is_refused_as_a_whole() {
    let mut harness = outside();
    harness.config(
        "[commands.view]\ncommand_line = \"view {paths}\"\n[keys.filelist]\nF9 = \"$view\"\n",
    );
    harness.enter_archive(Side::Left, vec![file("b.txt"), link("link.txt")]);
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.press("Up");
    assert_eq!(harness.cursor_name(Side::Left), "b.txt");
    harness.take_effects();

    harness.press("F9");

    assert_eq!(
        harness.log(),
        [
            format!("Reloaded {CONFIG_PATH}"),
            "Cannot run $view: link.txt in a.zip:/ is a link inside an archive, \
             which leads nowhere until extracted"
                .to_owned(),
        ]
    );
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn a_cancelled_temporary_extraction_starts_nothing() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("E");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.take_effects();

    harness.finish(Outcome::Cancelled);

    let effects = harness.take_effects();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Spawn { .. }))
    );
    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Edit cancelled")
    );
}

#[test]
fn a_failed_temporary_extraction_starts_nothing() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("E");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.take_effects();

    harness.finish(Outcome::Failed {
        on: FailedOn::Entry {
            item: 0,
            path: PathBuf::from("b.txt"),
            dest: PathBuf::from(TEMP),
        },
        at_destination: true,
        error: IoError::new("disk full"),
    });

    let effects = harness.take_effects();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Spawn { .. }))
    );
    assert_eq!(
        harness.log().last().cloned(),
        Some("Cannot edit a.zip:/b.txt: disk full in the temporary directory".to_owned())
    );
}

#[test]
fn a_temporary_extraction_with_skipped_entries_starts_nothing() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("E");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.operation(OperationEvent::Entry {
        item: 0,
        path: PathBuf::from("b.txt"),
        dest: PathBuf::from(TEMP),
        fate: EntryFate::Unwritable(IoError::new("sparse entries are not supported")),
    });
    harness.take_effects();

    harness.finish(Outcome::Completed { skipped: 1 });

    let effects = harness.take_effects();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Spawn { .. }))
    );
    assert_eq!(
        harness.log()[harness.log().len() - 2..],
        [
            "Skipped a.zip:/b.txt: sparse entries are not supported",
            "Cannot edit a.zip:/b.txt: 1 entry was skipped",
        ]
    );
}

#[test]
fn a_temporary_extraction_that_ends_without_starting_is_logged_as_the_command() {
    for (key, cancelled, failed) in [
        (
            "Ctrl+Enter",
            "Opening cancelled",
            "Cannot open a.zip:/b.txt: broken",
        ),
        (
            "Shift+Enter",
            "Opening cancelled",
            "Cannot open a.zip:/b.txt: broken",
        ),
        ("X", "Run cancelled", "Cannot run a.zip:/b.txt: broken"),
        (
            "F9",
            "Command cancelled",
            "Cannot start $view on b.txt in a.zip:/: broken",
        ),
    ] {
        for cancel in [true, false] {
            let mut harness = outside();
            harness.config(
                "[open_alternative.extensions]\ntxt = \"view {path}\"\n\
                 [commands.view]\ncommand_line = \"view {paths}\"\n[keys.filelist]\nF9 = \"$view\"\n",
            );
            harness.enter_archive(Side::Left, contents());
            harness.press("Down");
            harness.press("Down");
            assert_eq!(harness.cursor_name(Side::Left), "b.txt");
            harness.press(key);
            harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));

            let expected = if cancel {
                harness.finish(Outcome::Cancelled);
                cancelled.to_owned()
            } else {
                harness.finish(Outcome::Failed {
                    on: FailedOn::Whole,
                    at_destination: false,
                    error: IoError::new("broken"),
                });
                failed.to_owned()
            };

            assert_eq!(harness.log().last(), Some(&expected), "{key}");
        }
    }
}

#[test]
fn a_temporary_extraction_of_several_marked_entries_is_logged_with_their_number() {
    let mut harness = outside();
    harness.config(
        "[commands.view]\ncommand_line = \"view {paths}\"\n[keys.filelist]\nF9 = \"$view\"\n",
    );
    harness.enter_archive(Side::Left, contents());
    harness.press("Down");
    harness.press("Space");
    harness.press("Space");
    harness.press("F9");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    for (item, name) in ["docs", "b.txt"].into_iter().enumerate() {
        harness.operation(OperationEvent::Entry {
            item,
            path: PathBuf::from(name),
            dest: PathBuf::from(TEMP),
            fate: EntryFate::Unwritable(IoError::new("sparse entries are not supported")),
        });
    }

    harness.finish(Outcome::Completed { skipped: 2 });

    assert_eq!(
        harness.log().last().map(String::as_str),
        Some("Cannot start $view on 2 items (docs, b.txt) in a.zip:/: 2 entries were skipped")
    );
}

#[test]
fn a_temporary_extraction_with_a_conflict_skipped_still_starts_the_program() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("E");
    harness.operation(OperationEvent::TempDir(PathBuf::from(TEMP)));
    harness.take_effects();
    harness.operation(OperationEvent::Conflict {
        source: path(TEMP, "b.txt"),
        dest: path(TEMP, "b.txt"),
    });
    harness.press("s");
    assert_eq!(
        harness.take_effects(),
        vec![Effect::OperationReply(Reply::Skip { all: false })]
    );

    harness.finish(Outcome::Completed { skipped: 1 });

    let effects = harness.take_effects();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Spawn { .. })),
        "{effects:?}"
    );
}

#[test]
fn go_back_inside_an_archive_leaves_it_without_recording_it() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![dir("d")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("a.zip")]);
    harness.press("Down");
    harness.enter_archive(Side::Left, contents());
    assert_eq!(
        harness.history(Side::Left),
        [shown_place(LEFT), shown(LEFT, "d")]
    );
    harness.take_effects();

    harness.press("Ctrl+Shift+Left");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::new(PathBuf::from(LEFT))
    ));
    harness.load(Side::Left, vec![dir("d")]);
    assert_eq!(harness.view().left.path, shown_place(LEFT));
    assert_eq!(
        harness.history(Side::Left),
        [shown_place(LEFT), shown(LEFT, "d")]
    );
}

#[test]
fn history_popup_inside_an_archive_leaves_it_for_the_place_holding_it() {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![dir("d"), file("a.zip")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![]);
    harness.press("Ctrl+Shift+Left");
    harness.load(Side::Left, vec![dir("d"), file("a.zip")]);
    harness.press("Down");
    harness.press("Down");
    harness.enter_archive(Side::Left, contents());
    assert_eq!(
        harness.history(Side::Left),
        [shown_place(LEFT), shown(LEFT, "d")]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);
    harness.take_effects();

    harness.press("H");
    assert_eq!(
        harness.popup_labels(),
        [shown(LEFT, "d"), shown_place(LEFT)]
    );
    assert_eq!(harness.view().popup.unwrap().cursor, Some(1));
    harness.press("Enter");

    assert_eq!(harness.popup(), None);
    assert_eq!(
        harness.take_effects(),
        vec![
            Effect::Watch {
                side: Side::Left,
                path: PathBuf::from(LEFT),
            },
            Effect::ReadDir {
                side: Side::Left,
                location: Location::new(PathBuf::from(LEFT)),
                passwords: Passwords::default(),
                request: harness.latest_request(Side::Left),
            },
        ]
    );
    harness.load(Side::Left, vec![dir("d"), file("a.zip")]);
    assert_eq!(harness.view().left.path, shown_place(LEFT));
    assert_eq!(
        harness.history(Side::Left),
        [shown_place(LEFT), shown(LEFT, "d")]
    );
    assert_eq!(harness.app().pane(Side::Left).history().pos(), 0);
}

#[test]
fn the_state_saves_the_directory_holding_the_archive() {
    let mut harness = inside();

    harness.press("Alt+Z");
    let effects = harness.take_effects();
    let [Effect::SpawnNewWindow { state, .. }] = effects.as_slice() else {
        panic!("expected SpawnNewWindow, got {effects:?}");
    };
    assert_eq!(state.left.path, Some(PathBuf::from(LEFT)));

    harness.config("[filelist]\nsave_history = true\n");
    harness.press("Q");

    let effects = harness.take_effects();
    let [Effect::SaveState(state), Effect::Quit] = effects.as_slice() else {
        panic!("expected SaveState and Quit, got {effects:?}");
    };
    assert_eq!(state.left.path, Some(PathBuf::from(LEFT)));
    assert_eq!(state.left.history, vec![PathBuf::from(LEFT)]);
}

#[test]
fn a_change_to_the_archive_reloads_it_and_an_unreadable_one_logs_and_stays() {
    let mut harness = inside();

    harness.send(Msg::Io(IoEvent::LocationChanged {
        side: Side::Left,
        path: archive(),
    }));

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::ReadDir { location, .. }] if *location == root()
    ));

    harness.fail_load(Side::Left, "broken");
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Resolve { path, .. }] if *path == archive()
    ));

    harness.resolve(Side::Left, LEFT, Some("a.zip"));

    assert_eq!(
        harness.log().last().map(String::as_str),
        Some(format!("Cannot read {}: broken", shown(LEFT, "a.zip")).as_str())
    );
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Watch {
            side: Side::Left,
            path: archive(),
        }]
    );
    assert_eq!(harness.view().left.path, root().to_string());
}

#[test]
fn a_vanished_archive_falls_back_to_its_directory() {
    let mut harness = inside();
    harness.send(Msg::Io(IoEvent::LocationChanged {
        side: Side::Left,
        path: archive(),
    }));
    harness.fail_load(Side::Left, "gone");
    harness.take_effects();

    harness.resolve(Side::Left, LEFT, None);

    assert_eq!(
        harness.log().last().map(String::as_str),
        Some(
            format!(
                "Cannot open {}: not available; opened {LEFT}",
                shown(LEFT, "a.zip")
            )
            .as_str()
        )
    );
    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Watch { .. }, Effect::ReadDir { location, .. }]
            if *location == Location::new(PathBuf::from(LEFT))
    ));
}

#[test]
fn go_to_path_inside_an_archive_starts_with_the_archive_path() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("c.txt")]);

    harness.press("Shift+J");

    assert_eq!(harness.view().popup.unwrap().title, "Go to path");
    assert_eq!(harness.popup_fields(), [archive().display().to_string()]);
}

#[test]
fn copy_path_inside_an_archive_spells_the_path_through_the_archive() {
    let mut harness = inside();
    harness.config("[keys.filelist]\n\"Ctrl+C\" = \"copy_path\"\n");
    harness.press("Down");
    harness.press("Down");
    harness.take_effects();

    harness.press("Ctrl+C");

    assert!(matches!(
        harness.take_effects().as_slice(),
        [Effect::Clipboard { text, .. }] if text == "a.zip:/b.txt"
    ));
}

#[test]
fn copy_files_is_refused_inside_an_archive() {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");

    harness.press("Alt+C");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run copy_files: not available inside an archive"]
    );
}

#[test]
fn paste_files_is_refused_inside_an_archive() {
    let mut harness = inside();

    harness.press("Alt+V");

    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.log(),
        ["Cannot run paste_files: the pane is inside an archive"]
    );
}

// The left pane shows a directory with an archive, with the cursor on it.
fn outside() -> Harness {
    let mut harness = Harness::start(LEFT, RIGHT);
    harness.load(Side::Left, vec![file("a.zip"), file("note.txt"), dir("d")]);
    harness.load(Side::Right, vec![file("r.txt")]);
    harness.press("Down");
    harness.press("Down");
    assert_eq!(harness.cursor_name(Side::Left), "a.zip");
    harness.take_effects();
    harness
}

// The left pane is at the root of the archive.
fn inside() -> Harness {
    let mut harness = outside();
    harness.enter_archive(Side::Left, contents());
    harness.take_effects();
    harness
}

// The left pane is at the root of `inner.zip` inside the archive, with the
// cursor on `..`.
fn nested() -> Harness {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    harness.enter_archive(Side::Left, nested_contents());
    assert_eq!(harness.cursor_name(Side::Left), "..");
    harness.take_effects();
    harness
}

// As `nested`, reached by giving `pw` for the encrypted entry `inner.zip`.
fn nested_with_password() -> Harness {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Down");
    harness.press("Enter");
    harness.need_password(Side::Left, 0, false);
    harness.edit("pw");
    harness.press("Enter");
    harness.load(Side::Left, nested_contents());
    harness.take_effects();
    harness
}

// The left pane is at the root of `c.zip`, knowing its password `c`, and
// has just started to move to the right pane's place inside `inner.zip`,
// with the password `pw` the right pane knows.
fn syncing_from_another_archive() -> Harness {
    let mut harness = nested_with_password();
    harness.press("Shift+O");
    harness.load(Side::Right, nested_contents());
    harness.press("Backspace");
    harness.load(Side::Left, contents());
    harness.press("Backspace");
    harness.load(Side::Left, vec![file("a.zip"), file("c.zip")]);
    harness.press("Down");
    harness.press("Enter");
    harness.load(Side::Left, vec![file("x.txt")]);
    harness.press("Down");
    harness.press("E");
    harness.operation(OperationEvent::NeedPassword {
        archive: path(LEFT, "c.zip"),
        level: 0,
        retry: false,
    });
    harness.edit("c");
    harness.press("Enter");
    harness.finish(Outcome::Completed { skipped: 0 });
    assert_eq!(
        harness.archive_passwords(Side::Left),
        passwords(&[Some("c")])
    );
    harness.press("O");
    harness.take_effects();
    harness
}

// A copy of `b.txt` out of the archive has started.
fn copying_inside() -> Harness {
    let mut harness = inside();
    harness.press("Down");
    harness.press("Down");
    harness.press("Space");
    harness.press("C");
    assert!(harness.start_operation().is_some());
    harness
}

fn contents() -> Vec<Entry> {
    vec![
        dir("docs"),
        file("b.txt"),
        file("inner.zip"),
        file("secret.txt"),
    ]
}

fn nested_contents() -> Vec<Entry> {
    vec![dir("y"), file("c.txt")]
}

fn link(name: &str) -> Entry {
    Entry {
        kind: EntryKind::Symlink {
            target: Some(TargetKind::File { executable: false }),
        },
        ..file(name)
    }
}

// Normalized, as the place a pane enters is.
fn archive() -> PathBuf {
    normalize(&path(LEFT, "a.zip"))
}

fn root() -> Location {
    Location::archive_root(archive(), Some(ArchiveFormat::Zip))
}

fn nested_root() -> Location {
    root().nested_root("inner.zip", Some(ArchiveFormat::Zip))
}

fn c_root() -> Location {
    Location::archive_root(path(LEFT, "c.zip"), Some(ArchiveFormat::Zip))
}

fn entries(names: &[&str], password: Option<&str>) -> ArchiveEntries {
    ArchiveEntries {
        archive: archive(),
        path: ArchivePath {
            outer: Vec::new(),
            format: Some(ArchiveFormat::Zip),
            inner: Vec::new(),
        },
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        passwords: passwords(&[password]),
    }
}
