---
section: Fixed
issues: [#38]
---
- **Storage GC no longer deletes an object that another repository is still uploading** (#38). The check for a newer row of the same object compared each row with itself, because the IndentiaDB store read the table name inside a subquery as the inner row. An abandoned upload in one repository could therefore remove the bytes of a running push in another.
