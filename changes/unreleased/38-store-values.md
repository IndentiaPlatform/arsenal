---
section: Fixed
issues: [#38]
---
- **Several values reach the IndentiaDB store in the right form** (#38). Lists of timestamps now match stored timestamps, so build renames find their runs and a vulnerability database update no longer rescans packages that are current. A synced pacman package keeps its file list as a list. Text with a NUL byte is refused, so a scan whose result cannot be stored fails instead of passing as completed.
