---
wafu: minor
---

The log lists several items by name alone (`Deleted a, b from /home/user`) instead of `Deleted 2 items (a, b) from /home/user`, and no longer says `N of M items` when an operation stops early. The `Partly …` line is gone: an item some of whose entries were copied and some skipped is listed with the rest, and the line ends with `(N skipped)`, the number of `Skipped` lines above it. An item the operation stopped in is no longer listed. A command refused over names that end with a dot or a space now says `a. in C:\Users\me has a name that ends with …`.
