---
wafu: minor
---

`calculate_size` and `calculate_size_on_disk` now log each entry they could not read as `Skipped <path>: <reason>`, and the size line counts them as `(N skipped)` instead of `(N unreadable)`. The size line reads `<bytes> in N directories and M files`.
