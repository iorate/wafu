---
wafu: patch
---

On Windows, a failure of `new_window_as_admin` is logged with the Win32 error number, like the errors of file operations (`os error 1223` when the UAC prompt is declined).
