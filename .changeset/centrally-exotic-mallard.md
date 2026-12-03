---
wafu: minor
---

The log lists several items by name alone (`Deleted a, b from /home/user`) instead of `Deleted 2 items (a, b) from /home/user`, and no longer says `N of M items` when an operation stops early. An item some of whose entries were copied and some skipped is listed with the rest instead of on a `Partly …` line, and the line ends with `(N skipped)`, the number of `Skipped` lines above it. The `Partly …` line now lists only what an operation that failed or was cancelled left partway. A command refused over names that end with a dot or a space now says `a. in C:\Users\me has a name that ends with …`.
