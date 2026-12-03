---
wafu: patch
---

On Windows, a failed call to the system is now logged with the error number of the system, as in `Access is denied. (os error 5)`, instead of an HRESULT. This changes the lines that `show_free_space`, `new_window_as_admin`, `calculate_size`, and `calculate_size_on_disk` log on a failure.
