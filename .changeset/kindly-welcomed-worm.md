---
wafu: minor
---

An operation now logs each entry it skipped, replaced, or renamed as it happens, instead of all of them, grouped by kind, when it ends. A `find` that is cancelled or fails now keeps the directories it could not read in the log.
