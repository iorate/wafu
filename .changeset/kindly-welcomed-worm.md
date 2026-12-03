---
wafu: minor
---

An operation now logs each entry it skipped, replaced, or renamed as it happens, in the order they happen, instead of when the operation ends. The lines stay in the log when the operation is cancelled, also for `find`.
