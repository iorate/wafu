# Implementation Rules

The rules to follow when adding or changing a command, a default key, a setting, a log line, the text of a popup or the info line, or the user documentation. Read the section that matches the change.

## Names and Words

These rules apply to the names of both commands and settings.

- Write names in lowercase snake_case. `filelist` is one word.
- Spell words out. The only abbreviations are `admin`, `bg`, `chars`, `config`, `dir`, `env`, `exec`, `fg`, `info`, `max`, `min`, `ms`, `nop`, `os`, and `prev`.
- Use one word for one concept.
  - `open`: open the item under the cursor. This includes going into a directory or an archive, for which `enter` is not used.
  - `go`: move a pane to another place.
  - `sync`: make one pane show the place of the other.
  - `focus`: switch the active pane.
  - `find`: look below a directory. `search`: move the cursor by typed text. `filter`: narrow the list.
  - `other`: the opposite pane.
- The names of a pair differ in one word (`sync_to_other` and `sync_from_other`, `placement_from_left` and `placement_from_right`).
- A variant takes the name of its base with a modifier added at the end (`rename` and `rename_replace`, `cursor` and `cursor_inactive`).

In text shown to the user, write `directory`, not `folder`. Only the info line under a pane uses `dir` and `dirs`.

## Commands

Read [Names and Words](#names-and-words) first.

- An operation bound to a key in the file list or a preview is a named command. Commands take no arguments.
- `Target` decides whether a command works in the file list, the image preview, and the text preview. Make no exception for a single command, other than `nop`.
- Name a command as follows.
  - Start with `log_` if it acts on the log, and with `preview_` if it acts on a preview.
  - If it moves the cursor, the border between the panes, or the view of the log or a preview, name what moves and then the direction or destination (`cursor_top`, `split_left`, `log_page_up`). `jump_*` is an exception.
  - If it moves a pane to a fixed place, use `go_<destination>`; if the user types the destination, use `go_to_<what is typed>` (`go_parent`, `go_to_path`).
  - If all it does is let the user pick from a list, use the name of the list (`bookmarks`, `history`, `preview_encodings`).
  - Otherwise, start with a verb. Use `new_<what is made>` for making something. Leave out the object when it is the item under the cursor or the marked items (`copy`, `edit`); if that name is taken, add `files` (`copy_files`).
  - Add `_here` to a variant that writes to the active pane when its base writes to the other pane.
- Describe a command in one imperative sentence that starts with a capital letter and has no final period.
  - Say what happens once the user has answered, not that a popup opens.
  - Describe the behavior under the default settings. `open_alternative` is an exception, since it exists to do what the settings say.
  - Do not mention the default key.

## Default Keys

- Bind Shift and Ctrl+Shift with a letter to commands closely related to the one on the letter alone.
- Ctrl alone with a letter or a digit belongs to `jump_*`. Bind no other command to it.
- Use Alt with a letter only for commands that act on windows, panes, the history, volumes, the log, or the OS's clipboard.
- Do not use function keys.
- Do not add key sequences or aliases for key names.

## Settings

Read [Names and Words](#names-and-words) first.

- Put an item in one of the following places. `extends` is the only exception. Do not make a table for items that fit nowhere.
  - Data that the user lists: a table or an array at the top level (`[commands]`, `[[bookmarks]]`). If only one command uses it, name the table after the command (`[open_alternative]`).
  - Fonts: `[font]`. Colors, including those by extension, and opacity: `[colors]`.
  - The programs that wafu starts and how it starts them: `[programs]`.
  - Anything else: the table of the area it affects (`[filelist]`, `[preview.text]`, `[preview.image]`, or `[log]`). What the item affects decides the table, not where the key of the command works. An item that affects several areas appears in each of them under the same name.
- If an item affects only one command, put the name of the command in the name of the item or its table (`new_dir_goes_to_dir`, `max_find_matches`, `[open_alternative]`).
- Name a boolean with a present-tense verb that says what happens when it is `true`: the third person singular after a subject, and the base form without one (`time_shows_seconds`, `hide_log`). Do not use negative words.
- Write the values of a choice in lowercase snake_case (`"other_pane"`).
- Start the upper limit of a count or an amount of data with `max_`, and a lower limit with `min_`. Give a duration in milliseconds and end its name with `_ms`. Give an amount of data in bytes and end its name with `bytes`.
- Do not add sections or syntax for giving one item a different value on each OS or machine. `extends` is the way to do that.

## Log

What to log:

- A command that changes files or the clipboard logs its result when it finishes. It does not log that it has started.
- A command that starts an external program or the editor logs a `Started` line once the program has started. A normal exit is not logged.
- A new window, opening with the OS's default application, dragging, and the shell menu log nothing on success.
- A command that only changes the display, the cursor, or the place of a pane logs nothing on success.
- An operation that changes only wafu's own state logs its result if the result does not show on the screen (reloading the configuration, clearing the history).
- A command refused because of the OS, or because the pane is inside an archive, logs the reason.
- Nothing is logged when the cursor or a pane has nowhere to go, or when there is no filter or history to clear.

The form of a line:

- Start with a capitalized English word, never with a path or a command name. Do not end with a period.
- The basic form for a command that has processed items is `<past tense> <items> from|in <place> [to <destination>]` (`Copied a, b from /src to /dst`). Use `from` when the items leave the place or are copied out of it, and `in` when they stay there.
- The basic forms for a refusal and a failure of a command are as follows.
  - `Cannot run <command>: <reason>` when the situation is why the command is refused. Commands that can act on the marked items, external commands, and typed command lines also use this form when the name or the kind of an item is why they are refused, and the reason then names the item.
  - `Cannot <verb> <object>: <reason>` when the item under the cursor is why any other command is refused, when what the user typed is invalid (empty input aside), and when the work has failed.
- An entry that an operation has left out before going on is logged with `Skipped`, not `Cannot`.
- A reason written by wafu starts in lowercase, unless it starts with a proper noun, the name of an item, or a placeholder. Do not reword errors from the OS or a library.
- Give the same situation the same words as the reasons that already exist (`already exists`, `not a regular file`, `not available inside an archive`). The shape of the sentence may differ.
- List the chosen items with `Subject`.
- Write a place as a full path. Write a place inside an archive as `Location` displays it, without the directory that holds the archive (`a.zip:/dir`).
- Write a rename as `old -> new`.
- Do not quote paths, names, or command lines. Put a typed pattern in `"…"`.

## Popups and the Info Line

- The title is the words for the command, with only the first one capitalized (`Go to path`). A popup that no command opens is titled with the situation or with what it asks for (`File exists`, `Password`), and a progress popup with an `-ing` form (`Copying`). Leave out punctuation, item names, and counts.
- To tell apart titles that use the same words, add the difference in parentheses at the end (`Rename (replace)`, `Compress (here)`).
- The message under the title says only what the user needs in order to answer and cannot read from the panes behind. In a progress popup, it says what is being done.
- A confirmation before an operation that changes items irreversibly shows the name of every item. Do not replace the names with a count or cut the list short.
- The note is a hint about what to type, an error in what is typed, or the text for an empty list. Start it with a capital letter, unless it starts with the name of an item, and do not end it with a period.
- In a list for changing a value that is in effect, add ` *` to the end of the row of that value and open the list with the cursor on it.
- Besides the counts, the info line under a pane shows only what differs from the default, as `label: value` (`hidden: shown`).

## User Documentation

These rules apply to `README.md`, `docs/commands.md`, and `docs/configuration.md`.

- Say what to write and what to press. Leave out internals that have no bearing on that.
- Do not describe what happens for each mistake in the configuration. Do describe what would silently give the user something other than what they meant.
- Explain a thing in detail in one place, and link to it from the others.
