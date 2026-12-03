---
wafu: minor
---

`calculate_size` and `calculate_size_on_disk` now log each entry they could not read as `Skipped <path>: <reason>`. The line with the total counts them as `(N skipped)` instead of `(N unreadable)`, and reads `<bytes> in N directories and M files` instead of `<bytes>, N directories, M files`.
